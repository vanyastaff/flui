//! Edits of the render tree that the pipeline owner schedules work for.
//!
//! A caller outside this crate never holds `&mut RenderTree`: it names the
//! edit, and the owner makes it and marks the phases whose output the edit
//! invalidates. Child lists, a node's render object, its parent data and its
//! creation site change only through these operations, so no edit can be made
//! without its dirty marks.

use flui_foundation::panic::FirstPanic;
use flui_foundation::{CreationSite, RenderId};

use crate::{
    RenderUpdateImpact,
    parent_data::ParentData,
    storage::{CheckedOutObject, ParentEdge, RemovedNode, RenderNode, RenderTree, SubtreeBuffers},
};

use super::eviction::{evict_members, evict_records};
use super::{PipelineOwner, removed_nodes::RemovedNodes};
use crate::storage::ResolvedId;

/// The nodes a removal keeps room for between removals: the rows a scroll
/// takes away, not a page of thousands, which leaves once.
pub(super) const KEPT_REMOVED: usize = 1024;

/// The work a change of child membership invalidates on the parent: its layout
/// and its semantics children.
const MEMBERSHIP_IMPACT: RenderUpdateImpact =
    RenderUpdateImpact::LAYOUT.union(RenderUpdateImpact::SEMANTICS);

impl PipelineOwner {
    /// Makes `children`, in that order, the whole child list of `parent`, and
    /// returns whether the list changed.
    ///
    /// A listed child held by another parent moves here; a current child left
    /// out becomes a root (see `RenderTree::set_children` for the edge rules).
    /// On a change, `parent` and every parent a child left are marked for
    /// layout and semantics, whether the change was of order
    /// or of membership. [`Self::edit_render_children`] is the batch form,
    /// which marks a pure reorder for layout alone.
    pub fn set_render_children(&mut self, parent: RenderId, children: &[RenderId]) -> bool {
        let update = self.render_tree.set_children(parent, children);
        if !update.changed {
            return false;
        }
        let changed = std::iter::once(parent).chain(update.donors);
        self.apply_render_update_impacts(changed.map(|id| (id, MEMBERSHIP_IMPACT)));
        true
    }

    /// Runs `edit` over a batch of child-list edits and then marks each parent
    /// the batch changed, once.
    ///
    /// A parent whose membership changed (a child arrived, left, or was
    /// detached) is marked for layout and semantics; one whose
    /// children were only reordered is marked for layout. Marks are made after
    /// `edit` returns, against the committed tree, and a parent removed by then
    /// is skipped. An `edit` that panics leaves its edits made and unmarked.
    pub fn edit_render_children<T>(
        &mut self,
        edit: impl FnOnce(&mut RenderChildrenEdit<'_>) -> T,
    ) -> T {
        // Taken out for the batch, so an `edit` that panics drops its marks
        // with it rather than leaving them for the next batch to make.
        let mut marks = std::mem::take(&mut self.child_edit_marks);
        let mut batch = RenderChildrenEdit {
            tree: &mut self.render_tree,
            marks: &mut marks,
        };
        let output = edit(&mut batch);
        marks.merge();
        // A parent that is gone by now has nothing to mark.
        self.apply_render_update_impacts(marks.parents.iter().map(|&(parent, membership)| {
            let impact = if membership {
                MEMBERSHIP_IMPACT
            } else {
                RenderUpdateImpact::LAYOUT
            };
            (parent, impact)
        }));
        marks.reset();
        self.child_edit_marks = marks;
        output
    }

    /// Lends the render object at `id` to `update` when it is an `R`, and
    /// applies the impact `update` returns to `id`.
    ///
    /// Returns that impact, or `None` when `id` is stale or holds another
    /// type, in which case `update` does not run. An update that changes
    /// nothing the pipeline reads returns [`RenderUpdateImpact::NONE`].
    pub fn update_render_object<R: 'static>(
        &mut self,
        id: RenderId,
        update: impl FnOnce(&mut R) -> RenderUpdateImpact,
    ) -> Option<RenderUpdateImpact> {
        let render_object = self
            .render_tree
            .get_mut(id)?
            .downcast_render_object_mut::<R>()?;
        let impact = update(render_object);
        self.apply_render_update_impact(id, impact);
        Some(impact)
    }

    /// The render object at `id` when it is an `R`; `None` when `id` is stale
    /// or holds another type.
    #[must_use]
    pub fn render_object<R: 'static>(&self, id: RenderId) -> Option<&R> {
        self.render_tree.get(id)?.downcast_render_object::<R>()
    }

    /// Lends the parent data of the node at `id` to `update`, and applies the
    /// impact `update` returns to that node's render parent, the node that
    /// reads it.
    ///
    /// Returns that impact, or `None` when `id` is stale, in which case
    /// `update` does not run. A node with no render parent yet has nothing to
    /// mark. Installing or clearing parent data returns
    /// [`RenderUpdateImpact::NONE`] unless the caller knows a reader to
    /// invalidate.
    pub fn update_parent_data(
        &mut self,
        id: RenderId,
        update: impl FnOnce(&mut ParentDataSlot<'_>) -> RenderUpdateImpact,
    ) -> Option<RenderUpdateImpact> {
        let node = self.render_tree.get_mut(id)?;
        let impact = update(&mut ParentDataSlot { node });
        if let Some(parent) = self.render_tree.parent(id) {
            self.apply_render_update_impact(parent, impact);
        }
        Some(impact)
    }

    /// Records where the view that made the node at `id` was created, which
    /// an error naming the node reports. A stale `id` is a no-op; no phase
    /// reads the site, so nothing is marked.
    pub fn set_creation_site(&mut self, id: RenderId, site: CreationSite) {
        if let Some(node) = self.render_tree.get_mut(id) {
            node.set_creation_site(site);
        }
    }

    /// Pre-allocates room for `count` direct children on `parent` while its
    /// child list is still empty, so an initial mount of a wide parent does not
    /// reallocate repeatedly as children attach.
    pub fn reserve_render_children(&mut self, parent: RenderId, count: usize) {
        if count > 2
            && let Some(node) = self.render_tree.get_mut(parent)
            && node.links().is_leaf()
        {
            node.links_mut().reserve_children(count);
        }
    }
}

impl PipelineOwner {
    /// Removes the subtree rooted at `id` — THE dispose site.
    ///
    /// Removal is where owner-side state dies (the inversion of the
    /// "Drop will handle it" idea): a `Drop` impl has no
    /// `&PipelineOwner`, so it cannot evict dirty-queue entries — only
    /// this method can. Order:
    ///
    /// 1. collect the subtree's ids;
    /// 2. call [`RenderObject::detach`](crate::traits::RenderObject::detach)
    ///    on every id in the subtree (ADR-0013) — the tree-lifecycle
    ///    counterpart of `attach`, and the only place a render object can
    ///    tear down an `attach`-time subscription;
    /// 3. evict every id from ALL dirty queues (live + mid-phase) so
    ///    no phase walks a freed slot's stale entry;
    /// 4. take the subtree out of the tree, children first (each slot
    ///    advances its count or retires, so outstanding ids go stale);
    /// 5. clear `root_id` when the root itself was removed, and invalidate
    ///    the former parent;
    /// 6. drop the removed nodes, last: a render object's destructor runs
    ///    against a committed tree and owner, so one that panics loses no
    ///    bookkeeping.
    ///
    /// `Drop` on render objects remains strictly node-local (decoded
    /// images, shaped text, GPU handles).
    ///
    /// Returns the number of nodes removed. Inside a removal batch for the
    /// former parent of `id`
    /// ([`PipelineCell::with_batched_removals`](crate::pipeline::PipelineCell::with_batched_removals))
    /// that parent's child list keeps the stale id, and the parent is marked,
    /// until the batch ends and compacts that list once. Inside a teardown
    /// ([`PipelineCell::with_teardown`](crate::pipeline::PipelineCell::with_teardown))
    /// a member whose parent is a member stays in place and returns 0: its
    /// parent's removal takes it. Must not run mid-phase — the layout/paint
    /// walks hold raw borrows into the slab.
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a node's `detach` or destructor, or of the
    /// wake, after the whole subtree has left the tree: a panicking hook keeps
    /// no node in it.
    pub fn remove_render_object(&mut self, id: RenderId) -> usize {
        let Some(removed) = self.take_removed_render_object(id) else {
            return 0;
        };
        let count = removed.count();
        let room = removed.destroy();
        self.keep_removal_room(room);
        count
    }

    /// Puts a render object lent out of the node `id` back, or hands it back
    /// when the node is gone.
    pub(super) fn check_in(
        &mut self,
        id: RenderId,
        object: CheckedOutObject,
    ) -> Option<CheckedOutObject> {
        match self.render_tree.get_mut(id) {
            Some(node) => node.restore_render_object(object),
            None => Some(object),
        }
    }

    /// Steps 1 to 5 of [`remove_render_object`](Self::remove_render_object):
    /// the nodes leave the tree, and the caller destroys them, outside the
    /// borrow of this owner where it has one. `None` is a node the open
    /// teardown takes out with its parent.
    pub(super) fn take_removed_render_object(&mut self, id: RenderId) -> Option<RemovedNodes> {
        if self.teardown_takes(id) {
            return None;
        }
        let mut removed = self.start_removal();
        self.remove_into(id, &mut removed);
        Some(removed)
    }

    /// A removal that has taken nothing yet, in the kept buffer.
    pub(super) fn start_removal(&mut self) -> RemovedNodes {
        RemovedNodes {
            nodes: std::mem::take(&mut self.removed_nodes),
            failure: FirstPanic::new(),
        }
    }

    /// [`take_removed_render_object`](Self::take_removed_render_object) for
    /// one more subtree of the same removal.
    pub(super) fn remove_into(&mut self, id: RenderId, removed: &mut RemovedNodes) {
        debug_assert!(
            !self.scheduler.is_laying_out() && !self.scheduler.is_painting(),
            "remove_render_object during an active layout/paint phase — \
             the walks hold borrows into the slab; defer removal to \
             between-frame work",
        );
        let taken_before = removed.count();
        let former_parent = self.render_tree.parent(id);
        let batched = former_parent.is_some()
            && former_parent == self.removal_batch.parent.map(ResolvedId::id);
        let edge = if batched {
            ParentEdge::Compact
        } else {
            ParentEdge::Detach
        };

        if let Some(parent_id) = self.take_render_subtree(id, edge, removed) {
            if batched {
                self.removal_batch.stale = true;
            } else {
                // The wake is the host's code, and the nodes are still to destroy.
                removed
                    .failure
                    .contain(|| self.note_render_child_membership_changed(parent_id));
            }
        }
        let count = removed.count() - taken_before;
        // So is a subscriber's.
        removed.failure.contain(|| {
            tracing::debug!(?id, count, "remove_render_object: subtree disposed");
        });
    }

    /// Keeps `room`, the emptied buffer of a removal, for the next one, up to
    /// [`KEPT_REMOVED`] nodes of it.
    pub(super) fn keep_removal_room(&mut self, mut room: Vec<RemovedNode>) {
        room.shrink_to(KEPT_REMOVED);
        if room.capacity() > self.removed_nodes.capacity() {
            self.removed_nodes = room;
        }
    }

    /// Gives back the buffers a subtree removal fills and empties; a teardown
    /// that is open keeps its members.
    pub(super) fn release_removal_buffers(&mut self) {
        self.subtree_buffers = SubtreeBuffers::default();
        self.removed_nodes = Vec::new();
        self.teardown.release_room();
    }

    /// Opens a removal batch for the children of `parent`: until the
    /// matching [`end_removal_batch`](Self::end_removal_batch),
    /// [`remove_render_object`](Self::remove_render_object) of a child of
    /// `parent` leaves `parent`'s list to the batch's end. Returns whether it
    /// opened one: a parent the tree does not hold opens none, and a batch already open for
    /// another parent stays the open one;
    /// either way this scope's removals write their lists at once.
    pub(crate) fn begin_removal_batch(&mut self, parent: RenderId) -> bool {
        // A parent the tree does not hold (another owner's, a removed node's) opens no batch.
        let Some(parent) = self.render_tree.resolved_id(parent) else {
            return false;
        };
        match self.removal_batch.parent {
            None => {
                self.removal_batch.parent = Some(parent);
                self.removal_batch.depth = 1;
                true
            }
            Some(open) if open == parent => {
                self.removal_batch.depth += 1;
                true
            }
            Some(_) => false,
        }
    }

    /// Closes the innermost scope of the open removal batch. Closing the last
    /// one drops the removed ids from the batch's parent's child list in one
    /// pass and marks the parent as
    /// [`remove_render_object`](Self::remove_render_object) marks one: `k`
    /// removals from a parent of `n` children cost `O(n + k)`, not `O(k·n)`.
    pub(crate) fn end_removal_batch(&mut self) {
        self.removal_batch.depth = self.removal_batch.depth.saturating_sub(1);
        if self.removal_batch.depth > 0 {
            return;
        }
        let batch = std::mem::take(&mut self.removal_batch);
        // A parent removed later in the batch went with its list.
        if batch.stale
            && let Some(parent_id) = batch.parent.map(ResolvedId::id)
            && self.render_tree.contains(parent_id)
        {
            self.render_tree.drop_removed_children(parent_id);
            self.note_render_child_membership_changed(parent_id);
        }
    }

    /// Steps 1–5 of [`remove_render_object`](Self::remove_render_object) for
    /// the subtree at `id`: its nodes go into `removed`, undropped.
    /// Returns the former parent of `id`, whose membership changed, or `None`
    /// for a root or a stale `id`. Under [`ParentEdge::Compact`] the parent's
    /// list still names `id` and the caller compacts it.
    fn take_render_subtree(
        &mut self,
        id: RenderId,
        edge: ParentEdge,
        removed: &mut RemovedNodes,
    ) -> Option<RenderId> {
        let former_parent = self.render_tree.parent(id);
        let subtree = self
            .render_tree
            .collect_subtree(id, std::mem::take(&mut self.subtree_buffers));
        let members = subtree.members();
        if members.is_empty() {
            self.subtree_buffers = self
                .render_tree
                .take_subtree(subtree, edge, &mut removed.nodes);
            return None;
        }

        // Withdraw the entire subtree before any user-owned parent data or
        // detach hook can submit through a saved peer handle (ADR-0190).
        for &subtree_id in members.as_slice() {
            if let Some(node) = self.render_tree.get_mut(subtree_id) {
                let _ = node.begin_detachment();
            }
        }

        // ADR-0013: detach every node before eviction so attach-time
        // subscriptions can unsubscribe while their storage still exists. A
        // hook that panics stops neither the other hooks nor the removal.
        for &subtree_id in members.as_slice() {
            if let Some(node) = self.render_tree.get_mut(subtree_id) {
                removed.failure.contain(|| node.clear_parent_data());
                removed.failure.contain(|| node.detach());
            }
        }

        // No table keeps a record of a node that no longer exists. A stale
        // record could never be served to another node, since `RenderId` is
        // generational, but the tables would grow for the owner's lifetime.
        self.scheduler.evict(members);
        self.layout_poison.evict(members);
        self.paint_poison.evict(members);
        self.baseline_reads.evict(members);
        evict_members(self.pending_lazy_hosts.get_mut(), members);
        self.semantics_regions.kept.evict(members);
        evict_records(&mut self.last_child_paint_orders, members, |_, _| {});
        if let Some(scratch) = self.paint_scratch.as_mut() {
            scratch.evict(members);
        }
        // The scene nodes of the removed boundaries are retired by the paint
        // that republishes the parent naming them.
        evict_records(&mut self.boundary_records, members, |id, record| {
            self.follower_boundaries.remove(&id);
            self.follower_places.forget(&record.followers);
            self.orphans.push(record.into_orphan());
        });

        self.subtree_buffers = self
            .render_tree
            .take_subtree(subtree, edge, &mut removed.nodes);
        if self.root_id() == Some(id) {
            self.replace_root_id(None);
        }
        former_parent
    }

    /// Invalidates every parent phase whose output depends on child membership.
    pub(crate) fn note_render_child_membership_changed(&mut self, parent_id: RenderId) {
        self.apply_render_update_impact(parent_id, MEMBERSHIP_IMPACT);
    }

    /// Record a pure sibling-order change. Membership and semantics content
    /// are unchanged, but the parent must lay its children out again.
    pub fn note_render_children_reordered(&mut self, parent_id: RenderId) {
        self.apply_render_update_impact(parent_id, RenderUpdateImpact::LAYOUT);
    }
}

/// A batch of child-list edits, lent by
/// [`PipelineOwner::edit_render_children`], which marks the parents it
/// changed once the batch ends.
#[derive(Debug)]
pub struct RenderChildrenEdit<'a> {
    tree: &'a mut RenderTree,
    marks: &'a mut ChildEditMarks,
}

/// The parents one batch of child-list edits changed, each with whether it
/// gained or lost a child. Empty between batches.
///
/// A list, not a table addressed by slot: such a table grows to the slot of
/// the highest parent it records, so a batch that changed one parent paid for
/// the whole tree, and kept, it would hold four bytes per slot.
#[derive(Debug, Default)]
pub(super) struct ChildEditMarks {
    /// While the batch runs, one entry per mark, repeats included; after
    /// [`Self::merge`], one per parent in id order.
    parents: Vec<(RenderId, bool)>,
}

/// The entries [`ChildEditMarks`] keeps room for between batches. A larger
/// batch (a mount, which changes every parent it builds) gives back what it
/// grew past this, so the room kept follows a frame's edits, not the tree.
const KEPT_MARKS: usize = 256;

impl ChildEditMarks {
    /// Records that `parent` changed; `membership` when a child arrived or
    /// left.
    fn mark(&mut self, parent: RenderId, membership: bool) {
        self.parents.push((parent, membership));
    }

    /// Leaves one entry per parent, which gained or lost a child when any of
    /// its marks says so.
    fn merge(&mut self) {
        self.parents.sort_unstable_by_key(|&(parent, _)| parent);
        self.parents.dedup_by(|later, kept| {
            let same = later.0 == kept.0;
            if same {
                kept.1 |= later.1;
            }
            same
        });
    }

    /// Empties the marks for the next batch, keeping at most
    /// [`KEPT_MARKS`] entries of room.
    fn reset(&mut self) {
        self.parents.clear();
        self.parents.shrink_to(KEPT_MARKS);
    }
}

impl RenderChildrenEdit<'_> {
    /// The tree as the edits so far left it.
    #[must_use]
    pub fn tree(&self) -> &RenderTree {
        self.tree
    }

    /// Makes `children`, in that order, the whole child list of `parent`, as
    /// [`PipelineOwner::set_render_children`] does, and returns whether the
    /// list changed. `parent` is marked when the batch ends, and so is every
    /// parent a child left.
    pub fn set_children(&mut self, parent: RenderId, children: &[RenderId]) -> bool {
        let update = self.tree.set_children(parent, children);
        if update.changed {
            self.marks.mark(parent, update.membership_changed);
        }
        for donor in update.donors {
            self.marks.mark(donor, true);
        }
        update.changed
    }

    /// Detaches `child` from `parent`, writing both directions of the edge,
    /// and leaves `child` a root; `parent` is marked when the batch ends.
    ///
    /// A stale `parent` or `child` makes the call a no-op.
    ///
    /// # Panics (debug only)
    ///
    /// If `child`'s current parent is not `parent`.
    pub fn detach_child(&mut self, parent: RenderId, child: RenderId) {
        if !self.tree.contains(parent) || !self.tree.contains(child) {
            return;
        }
        self.tree.drop_child(parent, child);
        self.marks.mark(parent, true);
    }
}

/// The parent data of one node, lent by
/// [`PipelineOwner::update_parent_data`].
///
/// Parent data is the record a render parent keeps on each child (a flex
/// factor, a stack position, a sliver index), stored on the child.
#[derive(Debug)]
pub struct ParentDataSlot<'a> {
    node: &'a mut RenderNode,
}

impl ParentDataSlot<'_> {
    /// The node's parent data, `None` before any is installed.
    #[must_use]
    pub fn get(&self) -> Option<&dyn ParentData> {
        self.node.parent_data()
    }

    /// The node's parent data, mutably.
    pub fn get_mut(&mut self) -> Option<&mut dyn ParentData> {
        self.node.parent_data_mut()
    }

    /// The node's parent data when it is a `T`.
    pub fn downcast_mut<T: ParentData>(&mut self) -> Option<&mut T> {
        self.get_mut()?.downcast_mut::<T>()
    }

    /// Installs `data`, replacing what the node held. The replaced box is
    /// dropped without [`ParentData::detach`]: the node stays attached.
    pub fn set(&mut self, data: Box<dyn ParentData>) {
        self.node.set_parent_data(data);
    }

    /// Detaches and removes the node's parent data; returns whether it had
    /// any.
    pub fn clear(&mut self) -> bool {
        self.node.clear_parent_data()
    }
}

/// The removal batch open on an owner: the one parent whose child removals
/// it leaves to its end, how many scopes opened it, and whether a removal
/// left that parent's list naming a removed child. One owner for this state:
/// it changes only in `PipelineOwner`'s batch methods.
#[derive(Debug, Default)]
pub(super) struct RemovalBatch {
    /// The parent of the open batch; `None` between batches. One parent, not
    /// a set: a reconcile removes the children of one render parent, and a
    /// removal under any other parent (a row's own child, removed as its
    /// element unmounts before the row) writes that list at once, so nothing
    /// grows per removed row.
    parent: Option<ResolvedId>,
    /// Scopes open for `parent`; the batch ends when the last one closes.
    depth: u32,
    /// Whether `parent`'s list names a child removed in the batch.
    stale: bool,
}

#[cfg(test)]
mod tests {
    use flui_foundation::RenderId;

    use super::{ChildEditMarks, KEPT_MARKS};

    /// A parent marked more than once is listed once, in id order, and gained
    /// or lost a child when any of its marks says so; one parent's change of
    /// membership does not carry to the next.
    #[test]
    fn merged_marks_list_each_parent_once_with_any_membership_change() {
        let [first, second, third, fourth] = [1, 2, 3, 4].map(RenderId::new);
        let mut marks = ChildEditMarks::default();
        marks.mark(fourth, true);
        marks.mark(third, false);
        marks.mark(second, false);
        marks.mark(first, false);
        marks.mark(second, true);
        marks.mark(third, false);
        marks.mark(first, false);
        marks.merge();
        assert_eq!(
            marks.parents,
            [
                (first, false),
                (second, true),
                (third, false),
                (fourth, true)
            ]
        );
    }

    /// A batch that marked more parents than the room kept gives the rest
    /// back, so the room left follows a frame's edits, not the largest batch.
    #[test]
    fn a_reset_after_a_large_batch_keeps_only_the_room_for_a_frame() {
        let mut marks = ChildEditMarks::default();
        for slot in 1..=16 * KEPT_MARKS {
            marks.mark(RenderId::new(slot), true);
        }
        marks.merge();
        marks.reset();
        assert_eq!(marks.parents, Vec::new());
        assert!(
            marks.parents.capacity() <= KEPT_MARKS,
            "the marks keep room for {} entries after a reset",
            marks.parents.capacity()
        );
    }
}
