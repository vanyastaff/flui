//! Id-based keyed child reconciliation over the slab-resident
//! [`ElementTree`]: the reconciler of every element that already has
//! children.
//!
//! [`BuildOwner::build_scope`](crate::owner::BuildOwner) feeds the child views
//! such an element's build returned to [`reconcile_children_by_id`], which
//! permutes the parent's [`ElementNode::child_ids`](super::ElementNode) list,
//! reusing / inserting / removing real slab nodes through the [`ElementTree`]
//! accessors. An element without children has nothing to match: its first
//! build mounts them (`owner/build_owner/first_build.rs`). The single element
//! graph is the slab.
//!
//! It also emits one typed [`ReconcileEvent`] per child disposition on
//! the live path, so the `flui.tree.reconcile` stability boundary
//! is meaningful for normal reconciliation, not just a reference impl.
//!
//! # Emitted dispositions
//!
//! Emitted directly by this module: `Reuse` (top scan, same slot),
//! `Unmount` (an old child nothing claimed, or bounded update
//! recovery, at the child's OLD slot), `Reorder`/`Reuse` (a claim by key or by place, by
//! old-slot vs new-slot), and `Reuse`/`Reorder` for the bottom slice (by
//! `old_bottom == new_bottom`).
//!
//! The insert path delegates its event to
//! [`ElementTree::mount_or_substitute`](super::ElementTree::mount_or_substitute):
//! it emits `Mount` for a fresh element or substitute, or `Reparent` when it
//! successfully retakes a GlobalKey element — never both, so the reconciler
//! must NOT also emit a disposition for an insert.
//!
//! # The borrow discipline this module proves out
//!
//! The render tree learned the hard way that holding a `&mut` (or `&`)
//! into an arena across a *second* mutation of that arena is
//! Stacked/Tree-Borrows undefined behaviour: the first borrow's tag is
//! invalidated by the second access, and a later use through the first
//! borrow is UB even though the slots are distinct. The fix there was an
//! "extract-then-apply" shape; this module is built so that shape is the
//! *only* shape the function can take:
//!
//! 1. The parent's current child ids are cloned into an **owned**
//!    `Vec<ElementId>` and the parent borrow is dropped before any child
//!    mutation runs.
//! 2. Every read of an old child node ([`ElementTree::get`]) and every
//!    mutation ([`ElementTree::get_mut`] / [`ElementTree::insert`] /
//!    [`ElementTree::remove`]) takes a **fresh** borrow of `tree` that
//!    ends before the next statement. No borrow into the slab is ever
//!    alive across another slab access.
//! 3. The parent is re-borrowed exactly once at the very end to store
//!    the new child-id list, also when the pass panicked: what it placed
//!    and what it did not come to are lists of their own (`Pass`).
//!
//! There is **no `unsafe`, no raw pointer**, and no long-lived slab
//! reference anywhere in this file. The keyed-permutation matching is
//! reconstructed from owned snapshots (key hashes + view type ids) taken
//! up front, so the matching loop never holds a slab borrow either.
//!
//! # Matching semantics
//!
//! A new view reuses an old child when they share a concrete view type
//! **and** the same key (equal via
//! [`ViewKey::key_eq`](flui_foundation::ViewKey::key_eq)), or are both keyless
//! and stand at the same place of a tuple of children, or at none (`TuplePlace`).
//! Keyed children may move slots and keep their element (and thus their slab id
//! and state). A keyless child of a tuple is matched by its place, in order among
//! those of one place; outside a tuple it only matches positionally. Child order in
//! the result equals new-view order. The type and key part is the predicate the box
//! reconciler applies through `can_update_element`; here it is expressed
//! over the type-erased [`ElementBase`] accessors plus the typed
//! [`View`] surface.

use std::ops::{Deref, DerefMut};

use smallvec::SmallVec;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ElementId, RenderId};

use super::element_tree::{ChildPlace, ElementTree, ProvisionalOrder};
use super::reconcile_event::{self, ReconcileEvent, emit as emit_event};
use crate::RebuildReason;
use crate::key::hash_index::KeyHashIndex;
use crate::seq::TuplePlace;
use crate::view::{ElementBase, View};

/// Children a reconcile keeps on the stack: most parents hold a handful, and
/// a reconcile that fits allocates only the result it stores.
const INLINE_CHILDREN: usize = 8;

/// Reusable buffers [`reconcile_children_by_id`] takes from [`ElementTree`] so
/// repeated reconciles of wide or keyed parents do not allocate fresh vectors
/// and hash tables on each pass.
#[derive(Debug, Default)]
pub(super) struct ReconcileScratch {
    unclaimed: Vec<Option<ElementId>>,
    placed: Vec<ElementId>,
    reasons: Vec<RebuildReason>,
    keyed: KeyHashIndex,
}

impl ReconcileScratch {
    /// Children a buffer keeps room for between reconciles.
    const KEPT_CAPACITY: usize = 4_096;

    /// Empty every buffer and cap peak retention to [`Self::KEPT_CAPACITY`].
    fn reset(&mut self) {
        self.unclaimed.clear();
        self.unclaimed.shrink_to(Self::KEPT_CAPACITY);
        self.placed.clear();
        self.placed.shrink_to(Self::KEPT_CAPACITY);
        self.reasons.clear();
        self.reasons.shrink_to(Self::KEPT_CAPACITY);
        self.keyed.reset(Self::KEPT_CAPACITY);
    }

    /// Release all retained heap capacity under memory pressure.
    pub(super) fn release_room(&mut self) {
        self.unclaimed = Vec::new();
        self.placed = Vec::new();
        self.reasons = Vec::new();
        self.keyed.release_room();
    }
}

/// A buffer that stays on the stack up to `N` items when no reusable heap
/// vector is warm, and otherwise reuses the heap vector from [`ReconcileScratch`].
pub(in crate::tree) enum ScratchBuf<T, const N: usize> {
    Inline(SmallVec<[T; N]>),
    Heap(Vec<T>),
}

impl<T, const N: usize> ScratchBuf<T, N> {
    fn take(pool: &mut Vec<T>, needed: usize) -> Self {
        if needed <= N && pool.capacity() == 0 {
            Self::Inline(SmallVec::new())
        } else {
            let mut vec = std::mem::take(pool);
            vec.clear();
            vec.reserve(needed);
            Self::Heap(vec)
        }
    }

    pub(in crate::tree) fn push(&mut self, value: T) {
        match self {
            Self::Inline(inline) => inline.push(value),
            Self::Heap(vec) => vec.push(value),
        }
    }

    pub(in crate::tree) fn extend(&mut self, iter: impl IntoIterator<Item = T>) {
        match self {
            Self::Inline(inline) => inline.extend(iter),
            Self::Heap(vec) => vec.extend(iter),
        }
    }

    fn restore(self, pool: &mut Vec<T>) {
        if let Self::Heap(mut vec) = self
            && vec.capacity() > pool.capacity()
        {
            vec.clear();
            *pool = vec;
        }
    }
}

impl<T, const N: usize> Deref for ScratchBuf<T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Inline(inline) => inline.as_slice(),
            Self::Heap(vec) => vec.as_slice(),
        }
    }
}

impl<T, const N: usize> DerefMut for ScratchBuf<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        match self {
            Self::Inline(inline) => inline.as_mut_slice(),
            Self::Heap(vec) => vec.as_mut_slice(),
        }
    }
}

/// Reconcile the slab-resident children of `parent_id` against
/// `new_views`, then write the resulting child-id list back onto the
/// parent node.
///
/// On return, `parent_id`'s [`child_ids`](super::ElementNode::child_ids)
/// holds exactly `new_views.len()` ids in new-view order: a reused (and
/// `update`d) old child where type + key matched, or a freshly mounted child
/// (possibly a recovery substitute) otherwise. Old children that found no
/// match have been [`removed`](ElementTree::remove). Every
/// surviving child's [`slot`](super::ElementNode::slot) is refreshed to
/// its final index, so the node metadata stays coherent after a reorder.
///
/// # Borrow discipline
///
/// This function never holds a reference into `tree` across a second
/// `tree` access (see the module docs). The old child-id list is cloned
/// to an owned list before any mutation; each child mutation takes a
/// fresh `&mut tree`; the parent is re-borrowed only at the end. This is
/// the property the eventual atomic swap depends on, made structurally
/// unavoidable here.
///
/// # Arguments
///
/// * `tree` - the element arena; mutated in place.
/// * `parent_id` - the parent whose children are reconciled. If it does
///   not resolve (stale / absent id) the call is a no-op.
/// * `new_views` - the new child views, in slot order.
/// * `owner` - split-borrow [`ElementOwner`](crate::ElementOwner) handle
///   threaded into every child `insert` / `update` / `remove`.
///
/// # Complexity
///
/// `O(n + m)` average over `n` old children and `m` new views (one pass
/// over a [`KeyHashIndex`] plus the prefix/suffix scans). Worst case rises
/// to `O(n * m)` only when every new keyed view's hash collides into one
/// bucket whose candidates mostly fail the semantic `key_eq` check —
/// the cost of collision-resistant keyed matching. Both `n`
/// and `m` are bounded by the parent's fan-out, not the whole tree. The
/// index makes two allocations for the whole old middle, none per child.
///
/// # Panics
///
/// Goes on with a panic raised inside the pass, once the parent holds every
/// child the pass placed and every old one it did not come to: the next build
/// of the parent matches its views against those, with their state and their
/// `GlobalKey`s where they were.
pub(crate) fn reconcile_children_by_id(
    tree: &mut ElementTree,
    parent_id: ElementId,
    new_views: &crate::view::ChildViews,
    owner: &mut crate::ElementOwner<'_>,
) {
    let _reconcile_guard = tree.begin_reconcile(parent_id);

    // ── Step 1: extract. Clone the parent's current child ids into an
    // OWNED vec, then DROP the parent borrow. From here on no reference
    // into the slab outlives a single statement.
    let Some(parent_node) = tree.get(parent_id) else {
        // Stale or absent parent: nothing to reconcile. (A no-op, not a
        // panic: a caller may legitimately race a removed parent.)
        return;
    };
    let old_child_count = parent_node.child_ids().len();
    let old_slots = parent_node.child_slots();
    let new_len = new_views.len();
    let mut scratch = tree.take_reconcile_scratch();
    let mut unclaimed = ScratchBuf::take(&mut scratch.unclaimed, old_slots);
    if let Some(parent_node) = tree.get(parent_id) {
        tree.fill_children_by_slot(parent_node, &mut unclaimed);
    }
    let mut pass = Pass {
        parent: parent_id,
        unclaimed,
        placed: ScratchBuf::take(&mut scratch.placed, new_len),
        reasons: ScratchBuf::take(&mut scratch.reasons, new_len),
        keyed: std::mem::take(&mut scratch.keyed),
    };

    // ── Step 2: match, update, mount and remove.
    let mut failure = FirstPanic::new();
    failure.contain(|| pass.run(tree, new_views, owner));
    pass.schedule_placed(tree, new_views, owner);
    if failure.is_held() {
        // The note of the new order wakes the host of the window.
        failure.contain(|| pass.keep_what_is_left(tree));
        pass.restore_scratch(&mut scratch);
        scratch.reset();
        tree.put_reconcile_scratch(scratch);
        failure.resume();
        return;
    }

    debug_assert_eq!(
        pass.placed.len(),
        new_views.len(),
        "id-reconcile must produce exactly one child id per new view; \
         a phase dropped or duplicated a slot"
    );

    // ── Step 3: re-borrow the parent only when the child id list or slot
    // count changed. In-place dense updates (the common case) leave both
    // unchanged, so neither the slab write nor the render reorder mark is
    // needed; closing a trailing gap after a GlobalKey retake still calls
    // `set_child_ids` to compact `child_slots` without marking a reorder.
    let mut reordered = false;
    if let Some(parent_node) = tree.get_mut(parent_id) {
        reordered = parent_node.child_ids().len() != old_child_count
            || parent_node.child_ids() != &*pass.placed;
        if reordered || pass.unclaimed.len() != pass.placed.len() {
            parent_node.set_child_ids(&pass.placed);
        }
    }
    pass.restore_scratch(&mut scratch);
    scratch.reset();
    tree.put_reconcile_scratch(scratch);
    if reordered {
        // A retake installs its destination-local provisional order before
        // update/observer callbacks. Later keyed claims may still permute the
        // suffix, so the order is settled once the build is over.
        note_children_reordered(tree, parent_id);
    }
}

/// Have the render children below `parent` put in the order of its children
/// once the build is over.
fn note_children_reordered(tree: &mut ElementTree, parent: ElementId) {
    tree.mark_render_reorder_needed_for(parent);
    let Some(parent_node) = tree.get(parent) else {
        return;
    };
    let element = parent_node.element();
    if let Some(render_id) = element.render_id() {
        let pipeline = element
            .pipeline_owner()
            .expect("BUG: active render element must have a PipelineOwner when children reorder");
        pipeline.with_mut(|owner| owner.note_render_children_reordered(render_id));
    }
}

/// One pass over the children of a parent: what it has placed, and what is
/// left of the children the parent had.
///
/// A live child is in one of the two lists at every point where the pass runs
/// code of the application, so a panic there loses none.
struct Pass {
    parent: ElementId,
    /// The claim candidates, one a slot of the previous build. `Some(id)` while
    /// the child at that slot is unclaimed; `None` once a new view claimed it,
    /// and from the start where the child left for another parent: an empty
    /// slot ends the scans of phases 1 and 2, as a child of another type does.
    unclaimed: ScratchBuf<Option<ElementId>, INLINE_CHILDREN>,
    /// The new children, front to back in new-view order.
    placed: ScratchBuf<ElementId, INLINE_CHILDREN>,
    /// Why each child of `placed` is scheduled (same index), so fresh mounts
    /// and in-place updates remain distinguishable when the final depth-aware
    /// scheduling runs.
    reasons: ScratchBuf<RebuildReason, INLINE_CHILDREN>,
    /// Reusable hash index for keyed middle matching.
    keyed: KeyHashIndex,
}

impl Pass {
    fn restore_scratch(self, scratch: &mut ReconcileScratch) {
        self.unclaimed.restore(&mut scratch.unclaimed);
        self.placed.restore(&mut scratch.placed);
        self.reasons.restore(&mut scratch.reasons);
        scratch.keyed = self.keyed;
    }

    fn run(
        &mut self,
        tree: &mut ElementTree,
        new_views: &crate::view::ChildViews,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        let parent_id = self.parent;
        let old_len = self.unclaimed.len();
        let new_len = new_views.len();

        // ── Phase 1: sync the top of both lists while children match.
        // Same-slot reuse: update the old child in place, keep its id.
        let mut top = 0;
        while top < old_len && top < new_len {
            let view = view_at(new_views, top);
            if !self.unclaimed[top].is_some_and(|old_id| continues(tree, old_id, view)) {
                break;
            }
            self.update(tree, top, view, owner);
            top += 1;
        }
        // Fast path: every child matched positionally in Phase 1. Skip Phase 2,
        // `RemovalBatch` pipeline lookup/clone, `KeyHashIndex`, and Phases 3-5.
        if top == old_len && top == new_len {
            return;
        }

        // ── Phase 2: scan the bottom of both lists while children match.
        // Matches are RECORDED (the bounds shrink); the actual `update` runs
        // in phase 5a so every update is applied strictly front-to-back
        // (the ordering guarantee). A keyless list at a place of a tuple stops the
        // scan: its children match in order from its front, and from the back they
        // would match shifted when the list changed its length.
        let mut old_bottom = old_len;
        let mut new_bottom = new_len;
        while top < old_bottom && top < new_bottom {
            let view = view_at(new_views, new_bottom - 1);
            if !self.unclaimed[old_bottom - 1].is_some_and(|old_id| continues(tree, old_id, view)) {
                break;
            }
            let place = view.place();
            if view.key().is_none() && place != TuplePlace::NONE {
                let new_has_more =
                    new_bottom - 1 > top && view_at(new_views, new_bottom - 2).place() == place;
                let old_has_more = old_bottom - 1 > top
                    && self.unclaimed[old_bottom - 2]
                        .and_then(|old_id| tree.get(old_id))
                        .is_some_and(|old| old.place() == place);
                if new_has_more || old_has_more {
                    break;
                }
            }
            old_bottom -= 1;
            new_bottom -= 1;
        }

        // The removals of phases 3 and 5b each run in a removal batch for the
        // parent's render object when they may remove anything: a parent
        // dropping `k` of `n` render children compacts its render child list
        // once, not once per child.
        let batch = tree.get(parent_id).and_then(|node| {
            let element = node.element();
            Some(RemovalBatch {
                pipeline: element.pipeline_owner()?,
                parent: element.render_id()?,
            })
        });

        // ── Phase 3: index the remaining old middle by key hash, or by place and
        // type where it has no key but stands in a tuple of children; remove any
        // other old middle child (it can only match positionally, which
        // the top/bottom scans already exhausted).
        //
        // A bucket holds every OLD-SLOT INDEX of its hash, so two old children
        // with DISTINCT keys that collide on `u64` hash both stay claim
        // candidates (the symmetric collision defense). Phase 4 disambiguates
        // via the semantic `key_eq` inside `can_update_by_id`, and clears a
        // claim by index in O(1): indexing the bucket by slot, not id, is what
        // keeps phase 4 linear rather than O(n*m). The index's positions are
        // offsets from `top`.
        self.keyed.prepare(old_bottom - top);
        batched_removals(batch.as_ref().filter(|_| top < old_bottom), || {
            for old_slot in top..old_bottom {
                let Some(old_id) = self.unclaimed[old_slot] else {
                    continue;
                };
                if let Some(hash) = claim_hash_of(tree, old_id) {
                    // Keyed or placed: defer the claim to phase 4. FIFO bucket order
                    // preserves first-wins across true duplicate keys, and keeps the
                    // children of one place in the order they stand in.
                    self.keyed.insert(hash, old_slot - top);
                } else {
                    // Neither a key nor a place, and no positional match: remove.
                    self.remove(tree, old_slot, owner);
                }
            }
        });

        // ── Phase 4: sync the new middle front-to-back. A keyed or placed new view
        // claims its old match from `self.keyed`; everything else inserts a
        // fresh child.
        for new_slot in top..new_bottom {
            let new_view = view_at(new_views, new_slot);
            let claimed = claim_old_for_new(
                tree,
                new_view,
                &mut self.keyed,
                &self.unclaimed[top..old_bottom],
            );
            if let Some(offset) = claimed {
                self.update(tree, top + offset, new_view, owner);
            } else {
                // `mount_or_substitute` emits the disposition itself: `Mount`
                // for a fresh element or substitute, or `Reparent` when it
                // successfully retakes a GlobalKey element. Emitting here too
                // would double-fire on either path.
                let mounted = tree.mount_or_substitute(
                    new_view,
                    parent_id,
                    ChildPlace::Dense(new_slot),
                    owner,
                    ProvisionalOrder::during_reconcile(&self.placed, &self.unclaimed),
                    "mounting child during reconcile",
                );
                self.place(mounted.id(), RebuildReason::InitialMount);
            }
        }

        // ── Phase 5a: apply the bottom matches recorded in phase 2, now
        // strictly front-to-back, keeping each reused child's id.
        for offset in 0..(old_len - old_bottom) {
            let view = view_at(new_views, new_bottom + offset);
            self.update(tree, old_bottom + offset, view, owner);
        }

        // ── Phase 5b: remove any old child never claimed.
        let unclaimed_left = self.unclaimed.iter().any(Option::is_some);
        batched_removals(batch.as_ref().filter(|_| unclaimed_left), || {
            for old_slot in 0..old_len {
                self.remove(tree, old_slot, owner);
            }
        });
    }

    /// Append `child`, the next one of the new build.
    fn place(&mut self, child: ElementId, reason: RebuildReason) {
        self.placed.push(child);
        self.reasons.push(reason);
    }

    /// Update the unclaimed child at `old_slot` with `new` through the bounded
    /// update primitive, and place what then stands there: the child, or the
    /// substitute for one whose hook panicked.
    fn update(
        &mut self,
        tree: &mut ElementTree,
        old_slot: usize,
        new: &crate::BoxedView,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        let parent_id = self.parent;
        let new_slot = self.placed.len();
        let id = self.unclaimed[old_slot]
            .expect("BUG: a pass updates only a child it found unclaimed at its slot");
        // What the `Unmount` of a substituted child names, read before the update
        // replaces the view.
        let substituted = reconcile_event::enabled().then(|| {
            let resident = tree
                .get(id)
                .expect("BUG: a reconcile update candidate must resolve before its bounded update");
            (resident.element().view_type_id(), resident.key_hash())
        });

        let now = tree.update_or_substitute(
            id,
            new,
            ChildPlace::Dense(new_slot),
            owner,
            "updating child during reconcile",
        );
        self.unclaimed[old_slot] = None;
        if now != id {
            // The substitute emitted its own `Mount`, and has no prior
            // identity to move.
            self.place(now, RebuildReason::InitialMount);
            if let Some((old_view_type, old_key_hash)) = substituted {
                emit_event(|| {
                    ReconcileEvent::unmount(parent_id, old_slot, old_view_type, old_key_hash)
                });
            }
            return;
        }
        self.place(id, RebuildReason::ParentUpdate);

        // Keeping a keyed child is a declaration of that key just as much as
        // mounting one is: a parent that holds its `GlobalKey` child across a
        // rebuild is still claiming the key this frame, and the frame boundary
        // must see that claim or a second parent grafting the same element
        // would look like a lone, legal reparent. The reservation is recorded
        // on the reuse branch as well as on inflate.
        let key = new.key();
        if let Some(key) = key
            && key.is_global_key()
        {
            owner.reserve_global_key(parent_id, id, key);
        }
        let key_hash = || key.map(flui_foundation::ViewKey::key_hash);
        let view_type = new.view_type_id();
        if old_slot == new_slot {
            emit_event(|| ReconcileEvent::reuse(parent_id, new_slot, view_type, key_hash()));
        } else {
            emit_event(|| ReconcileEvent::reorder(parent_id, new_slot, view_type, key_hash()));
            // ADR-0040: a keyed match pulled the surviving child across slots,
            // or the bottom slice shifted because the middle resized.
            crate::owner::emit_observation(owner.tree_observer, |o| {
                o.element_moved(&flui_foundation::observe::ElementMoved::new(
                    id, parent_id, new_slot,
                ));
            });
        }
    }

    /// Remove the child at `old_slot`, if it is still unclaimed.
    fn remove(
        &mut self,
        tree: &mut ElementTree,
        old_slot: usize,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        let Some(old_id) = self.unclaimed[old_slot] else {
            return;
        };
        // Capture identity before the slab frees the slot, and hash the key, which
        // is code of the application, while the child is in the list; only for a
        // subscriber, since nothing else reads them.
        let unmounted = reconcile_event::enabled()
            .then(|| Some((view_type_of(tree, old_id)?, key_hash_of(tree, old_id))))
            .flatten();
        self.unclaimed[old_slot] = None;
        remove_child(tree, old_id, owner);
        if let Some((view_type, key_hash)) = unmounted {
            emit_event(|| ReconcileEvent::unmount(self.parent, old_slot, view_type, key_hash));
        }
    }

    /// Stamp each placed child's `slot` field to its final position and
    /// schedule it for build.
    ///
    /// A reused child keeps the slot it was first inserted at unless it is
    /// refreshed here; after a reorder that would leave `node.slot()`
    /// disagreeing with the child's actual index in `child_ids`.
    ///
    /// Each child rebuilds as its OWN `build_scope` drain entry, not via a
    /// recursive build call from this parent. So every child that still needs
    /// a build is pushed onto the dirty heap here: a freshly inserted child
    /// (dirty by construction) and a reused child whose `update` re-set its
    /// dirty flag both qualify; a reused child left clean by an idempotent
    /// update is skipped. The child's own depth (`parent_depth + 1`, stamped by
    /// `insert`) orders the heap so parents drain before children.
    fn schedule_placed(
        &self,
        tree: &mut ElementTree,
        new_views: &crate::view::ChildViews,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        for (slot, (&id, &reason)) in self.placed.iter().zip(self.reasons.iter()).enumerate() {
            let Some(node) = tree.get_mut(id) else {
                continue;
            };
            node.set_slot(slot);
            node.set_place(view_at(new_views, slot).place());
            if node.element().is_dirty() {
                let depth = node.depth();
                owner.schedule_build_for(id, depth, reason);
            }
        }
    }

    /// Leave the parent of a pass that panicked with the children placed so
    /// far, followed by the old ones the pass did not come to, each at its old
    /// slot or, where a placed child stands there now, at the next free one.
    #[cold]
    #[inline(never)]
    fn keep_what_is_left(&self, tree: &mut ElementTree) {
        let mut children: SmallVec<[ElementId; INLINE_CHILDREN]> =
            SmallVec::with_capacity(self.placed.len());
        children.extend(
            self.placed
                .iter()
                .copied()
                .filter(|&id| tree.get(id).is_some()),
        );
        let mut slots = self.placed.len();
        for (old_slot, id) in self.unclaimed.iter().enumerate() {
            // An update that failed twice took its child out of the tree, and a
            // `GlobalKey` may have moved one, here or to another parent.
            let Some(id) = *id else {
                continue;
            };
            let Some(node) = tree.get_mut(id) else {
                continue;
            };
            if node.parent() != Some(self.parent) || self.placed.get(node.slot()) == Some(&id) {
                continue;
            }
            let slot = slots.max(old_slot);
            node.set_slot(slot);
            children.push(id);
            slots = slot + 1;
        }
        if let Some(parent_node) = tree.get_mut(self.parent) {
            parent_node.set_child_ids_among(&children, slots);
            note_children_reordered(tree, self.parent);
        }
    }
}

/// Whether the slab child `old_id` can be updated in place by `new` —
/// same concrete view type AND matching key.
///
/// Reads the old
/// side from the slab through a **fresh, immediately-dropped**
/// [`ElementTree::get`] borrow rather than from a `&dyn ElementBase`
/// held by the caller. A stale / absent `old_id` is treated as
/// not-updatable (returns `false`), never a panic.
///
/// Two keyless views match; a keyed one matches only a keyed one that
/// [`ViewKey::key_eq`](flui_foundation::ViewKey::key_eq) calls equal. No
/// hash is compared first: `key_eq` is a type check and one comparison,
/// where a hash of each side is two passes of the key's `Hash` (SipHash for
/// a `ValueKey`), and a claim from [`KeyHashIndex`] already matched hashes.
pub(crate) fn can_update_by_id(tree: &ElementTree, old_id: ElementId, new: &dyn View) -> bool {
    let Some(node) = tree.get(old_id) else {
        return false;
    };
    let old: &dyn ElementBase = node.element();

    if old.view_type_id() != new.view_type_id() {
        return false;
    }
    match (old.current_key(), new.key()) {
        (None, None) => true,
        (Some(old_key), Some(new_key)) => new_key.key_eq(old_key),
        (None, Some(_)) | (Some(_), None) => false,
    }
}

/// Whether `new` is the next configuration of its sibling `old_id`: it can update it
/// ([`can_update_by_id`]), and where neither has a key both stand at one place of their parent's
/// tuple of children.
///
/// The place tells a keyless child from the siblings of its type when an `Option` or a list before
/// it comes to hold another number of children. A key says more than a place, so a keyed child
/// moves between places with its state.
fn continues(tree: &ElementTree, old_id: ElementId, new: &crate::BoxedView) -> bool {
    can_update_by_id(tree, old_id, new)
        && (new.key().is_some()
            || tree
                .get(old_id)
                .is_some_and(|old| old.place() == new.place()))
}

/// The hash a new view claims the old child `old_id` by: its key's, or where it has none that of
/// its place and type. `None` for a keyless child outside every tuple.
fn claim_hash_of(tree: &ElementTree, old_id: ElementId) -> Option<u64> {
    let node = tree.get(old_id)?;
    node.key_hash()
        .or_else(|| node.place().child_hash(node.element().view_type_id()))
}

/// The key hash of the slab child `old_id`, or `None` if it is keyless
/// (or its id no longer resolves).
///
/// Reads through a fresh, immediately-dropped [`ElementTree::get`]
/// borrow — no slab reference escapes this call.
fn key_hash_of(tree: &ElementTree, old_id: ElementId) -> Option<u64> {
    tree.get(old_id)?.key_hash()
}

/// The view `TypeId` of the slab child `old_id`, or `None` if its id no
/// longer resolves.
///
/// Read through a fresh, immediately-dropped [`ElementTree::get`] borrow
/// so the captured identity survives the subsequent `remove` of the node
/// — the `Unmount` disposition needs the type the child *had* before the
/// slab freed its slot.
fn view_type_of(tree: &ElementTree, old_id: ElementId) -> Option<std::any::TypeId> {
    Some(tree.get(old_id)?.element().view_type_id())
}

/// Claim the old-middle child a keyed or placed `new_view` should reuse, returning
/// its index in `old_middle` and removing that index from `claimable` so a
/// later duplicate-key view cannot reclaim it (first-wins). The caller
/// clears the slot by index in O(1) — there is no per-claim scan of the
/// old slots.
///
/// Walks the whole hash bucket (distinct keys can collide on `u64`) and
/// returns the index of the first candidate that [`continues`]
/// accepts — non-matching candidates stay in the bucket for a later view.
/// Returns `None` for a new view with neither (those only match positionally,
/// already handled by the top/bottom scans) or when no candidate matches.
fn claim_old_for_new(
    tree: &ElementTree,
    new_view: &crate::BoxedView,
    claimable: &mut KeyHashIndex,
    old_middle: &[Option<ElementId>],
) -> Option<usize> {
    let hash = match new_view.key() {
        Some(key) => key.key_hash(),
        None => new_view.place().child_hash(new_view.view_type_id())?,
    };
    claimable.claim(hash, |offset| {
        old_middle[offset].is_some_and(|old_id| continues(tree, old_id, new_view))
    })
}

/// Remove the slab child `id` AND its whole subtree.
///
/// The slab is the single element graph, so
/// [`ElementTree::remove`] frees ONLY `id`'s own slot — it does not
/// recurse children. A bare `tree.remove(id)` would therefore orphan
/// every descendant: leaked in the slab with its `on_unmount` (GlobalKey
/// deregistration, dependent cleanup, render-object detach) never run and
/// its `parent` edge left dangling at a freed slot.
///
/// Two cases, branched on the top node's keyed-ness, peeked via
/// `registered_global_key` BEFORE touching anything:
/// - **Keyed top** → soft-removes via `remove` into the inactive queue and
///   returns immediately, leaving the subtree intact in the slab.
///   [`BuildOwner::finalize_tree`](crate::owner::BuildOwner::finalize_tree) later
///   re-collects that subtree and tears it down deepest-first, preserving
///   the same-frame GlobalKey retake window. The subtree snapshot below is
///   never needed for this branch, so checking keyed-ness first avoids
///   paying for that walk on every keyed-top removal.
/// - **Unkeyed top** → its descendants are freed here deepest-first via
///   [`ElementTree::remove_finalized`](crate::tree::ElementTree::remove_finalized)
///   BEFORE the top's own `remove`, mirroring `finalize_tree`'s
///   reverse-pre-order drain so no parent slot is freed before its
///   children — see the ordering rationale below.
///
/// A keyed *descendant* of an unkeyed top is freed (not soft-removed) — it
/// loses its retake window because its ancestor is already gone. The active
/// GlobalKey move path only applies while the keyed element itself remains
/// active and registered; the contract here is that every descendant unmounts
/// exactly once.
///
/// Order for an unkeyed top: descendants unmount deepest-first BEFORE the
/// top, not after. An element's own `unmount` (`RenderBehavior::on_unmount`)
/// looks up its render object by id and calls the view-level
/// `did_unmount_render_object` hook ONLY if that lookup still succeeds —
/// which is how `MouseRegion`/`ClipPath`/`Listener` unregister from the
/// owner-local interaction lane on unmount. The top's own render-object
/// removal cascades (`PipelineOwner::remove_render_object` recurses over
/// descendants), so unmounting the top first would delete every descendant's
/// render object before that descendant's own `unmount` ever ran — silently
/// skipping its view-level hook and orphaning its interaction-lane
/// registration for the life of the owner. Freeing descendants first makes
/// each one's own render-object removal (part of its own `unmount`) a no-op
/// by the time the top's cascade would otherwise have reached it.
///
/// Stale / absent ids are a no-op inside `remove` / `remove_finalized`.
///
/// The parent claims no key for the child: its claims of this frame are
/// dropped as its build starts (`GlobalKeyReservations::note_parent_rebuild`),
/// and the pass has made one only for the children it keeps.
fn remove_child(tree: &mut ElementTree, id: ElementId, owner: &mut crate::ElementOwner<'_>) {
    // One implementation, two callers: `remove_subtree` stops at a `GlobalKey`'d
    // descendant, and an ORDINARY dense parent must stop there too, so it does
    // not keep its own copy of the subtree walk.
    //
    // `remove_subtree` handles the keyed-top case identically (it soft-removes
    // and returns without walking), so delegating loses nothing.
    tree.remove_subtree(id, owner, super::SubtreeRemoval::DeactivateKeyed);
}

/// The new view at `index`; every index the reconciler reads stays below
/// `new_views.len()`.
fn view_at(new_views: &crate::view::ChildViews, index: usize) -> &crate::BoxedView {
    new_views
        .get(index)
        .expect("BUG: a reconcile index stays below the new view count")
}

/// The removal batch a reconcile opens: the parent element's render object
/// on its pipeline.
struct RemovalBatch {
    pipeline: flui_rendering::pipeline::PipelineCell,
    parent: RenderId,
}

/// Runs `remove` in `batch`
/// ([`PipelineCell::with_batched_removals`](flui_rendering::pipeline::PipelineCell::with_batched_removals)),
/// or directly when the parent has no render object or nothing is left to
/// remove.
fn batched_removals<R>(batch: Option<&RemovalBatch>, remove: impl FnOnce() -> R) -> R {
    match batch {
        Some(batch) => batch.pipeline.with_batched_removals(batch.parent, remove),
        None => remove(),
    }
}

#[cfg(test)]
#[path = "id_reconcile/tests.rs"]
mod tests;
