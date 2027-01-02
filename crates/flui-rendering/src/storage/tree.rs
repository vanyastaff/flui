//! RenderTree - Slab-based render object storage.
//!
//! This module provides efficient storage and tree operations for render
//! objects.

use super::child_transforms::ChildTransforms;
use super::node_slab::{Ledger, NodeSlab, TreeLease};
#[cfg(any(test, feature = "testing"))]
use flui_foundation::generation::SealPool;
use flui_foundation::generation::{SealRefused, SlotName};
use flui_foundation::geometry::Matrix4;
#[cfg(any(test, feature = "testing"))]
use flui_foundation::markers;
use flui_foundation::{RenderId, SlotKey, SlotSet};

use super::node::{RemovedNode, RenderNode};
#[cfg(any(test, feature = "testing"))]
use crate::protocol::{BoxProtocol, RenderObject, SliverProtocol};

// ============================================================================
// RenderTree
// ============================================================================

/// Slab-based storage for render objects.
///
/// Provides O(1) render object access by RenderId and tree navigation
/// operations.
///
/// # Thread Safety
///
/// RenderTree is deliberately `!Send + !Sync`: it is owned by
/// exactly one [`PipelineOwner`](crate::pipeline::PipelineOwner), checked
/// out through exactly one
/// [`PipelineCell`](crate::pipeline::PipelineCell) on exactly one thread.
///
/// # Editing
///
/// Outside this crate a tree is read through
/// [`PipelineOwner::render_tree`](crate::pipeline::PipelineOwner::render_tree)
/// and edited only through the owner's operations
/// ([`PipelineOwner::set_render_children`](crate::pipeline::PipelineOwner::set_render_children),
/// [`PipelineOwner::update_render_object`](crate::pipeline::PipelineOwner::update_render_object),
/// [`PipelineOwner::update_parent_data`](crate::pipeline::PipelineOwner::update_parent_data),
/// the `insert*` and `remove_render_object` family), each of which marks what
/// its edit invalidates. The structural methods here are crate-private; a
/// test that needs a state no owner operation builds uses `testing::raw_tree`.
#[derive(Debug)]
pub struct RenderTree {
    /// Slot storage for nodes. It mints every [`RenderId`] and empties every
    /// slot, so a slot's generation and its occupant never disagree: a
    /// removed node's ids go stale, and a slot that runs out of generations
    /// retires instead of reissuing one.
    nodes: NodeSlab,

    /// The nodes whose render object adds input regions
    /// ([`RenderNode::reports_input_regions`]), registered as they enter and leave the
    /// slab, so collecting a window's regions starts from them instead of walking the tree.
    input_region_sources: SlotSet<RenderId>,

    /// The transforms of the children a sliver placed under one, beside the
    /// slab: see [`ChildTransforms`].
    child_transforms: ChildTransforms,

    /// How many times the tree's nodes were opened for writing: each exclusive
    /// borrow of its slab ([`Self::slab_mut`]) counts one. The root a hit test
    /// starts from is the owner's, which counts its own changes. See
    /// [`Self::revision`].
    revision: u64,
}

/// The depth of a child under a parent at `parent_depth`.
fn child_depth(parent_depth: u16) -> u16 {
    parent_depth
        .checked_add(1)
        .expect("BUG: render tree depth exceeds u16::MAX (or a parent cycle)")
}

/// What a child-list edit of the render tree (`RenderTree::set_children`)
/// changed.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[must_use]
#[non_exhaustive]
pub struct ChildrenUpdate {
    /// The parent's child list differs from before, in order or membership.
    pub changed: bool,
    /// A child arrived from elsewhere or left the parent.
    pub membership_changed: bool,
    /// The former parents of the children that arrived, one entry per
    /// arrival.
    pub donors: Vec<RenderId>,
}

/// An id its tree resolved when it was taken: what the owner keeps of an argument past the call
/// (the root slot, the open removal batch's parent, the open teardown's members), so none of them
/// keeps an id of another owner or of a removed node (ADR-0565 §2). It says the id resolved when it
/// was taken, not that it still does: a question put to kept state resolves first, then asks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct ResolvedId(RenderId);

impl ResolvedId {
    /// The id the tree resolved.
    pub(crate) fn id(self) -> RenderId {
        self.0
    }
}

impl SlotKey for ResolvedId {
    #[inline]
    fn slot(self) -> usize {
        self.0.slot()
    }
}

/// The constructors of a test or a bench, which panic where [`RenderTree::try_new`] refuses.
#[cfg(any(test, feature = "testing"))]
impl RenderTree {
    /// An empty tree.
    ///
    /// # Panics
    ///
    /// When the render id domain's table has no seal: see
    /// [`PipelineOwner::new`](crate::pipeline::PipelineOwner::new).
    #[must_use]
    #[track_caller]
    #[expect(
        clippy::new_without_default,
        reason = "a tree leases a seal, which can be refused, so no `Default` builds one (ADR-0565 §3)"
    )]
    pub fn new() -> Self {
        Self::try_new().unwrap_or_else(|refusal| crate::pipeline::owner_bound_refused(refusal))
    }
}

impl RenderTree {
    /// An empty tree on a seal of the render id domain's table, so its ids resolve in no other
    /// tree of the process (ADR-0565 §3).
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the table has no seal to lease: 4 095 trees live, or every seal
    /// is spent.
    pub fn try_new() -> Result<Self, SealRefused> {
        Ledger::lease().map(Self::on_ledger)
    }

    /// An empty tree whose slab keeps `ledger`.
    fn on_ledger(ledger: Ledger) -> Self {
        Self {
            nodes: NodeSlab::on(ledger),
            input_region_sources: SlotSet::new(),
            child_transforms: ChildTransforms::default(),
            revision: 0,
        }
    }

    /// An empty tree on a seal of `seals`, a test's own table.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn try_new_in(
        seals: &'static SealPool<markers::Render>,
    ) -> Result<Self, SealRefused> {
        seals
            .lease()
            .map(|lease| Self::on_ledger(Ledger::on(lease)))
    }

    /// `id` as an id this tree holds now, or `None` for an id of another owner, of a removed
    /// node or of no node: the one way to a [`ResolvedId`].
    #[must_use]
    pub(crate) fn resolved_id(&self, id: RenderId) -> Option<ResolvedId> {
        self.contains(id).then_some(ResolvedId(id))
    }

    /// Marks the node `id` as a member of the pipeline's open teardown, or as none.
    pub(crate) fn set_in_teardown(&mut self, id: RenderId, member: bool) {
        self.nodes.set_in_teardown(id, member);
    }

    /// Whether the node `id` and its parent are both members of the teardown.
    #[must_use]
    pub(crate) fn in_teardown_with_parent(&self, id: RenderId) -> bool {
        self.nodes.in_teardown_with_parent(id)
    }

    /// The id `name` names in this tree: its slot holds a node at that count (ADR-0565 §4).
    #[must_use]
    pub(crate) fn named(&self, name: SlotName) -> Option<RenderId> {
        self.nodes.named(name)
    }

    /// A count that names this state of the tree: it grows each time the tree is
    /// opened for writing, so two equal readings promise that no node, link or
    /// geometry changed between them. A reading that grew promises
    /// nothing either way: a write that changed nothing still counts.
    ///
    /// What a hit test at a fixed position reads of the tree is unchanged
    /// while this is ([`PipelineOwner::hit_revision`](crate::pipeline::PipelineOwner::hit_revision)).
    #[inline]
    #[must_use]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The slab, borrowed for writing. Every write to the tree's nodes goes
    /// through here and counts toward [`Self::revision`]; reads use the field.
    fn slab_mut(&mut self) -> &mut NodeSlab {
        self.revision += 1;
        &mut self.nodes
    }

    /// Writes `child_id`'s parent link into its slot header, the only place the link lives, so
    /// the layout lease and every other reader see one value.
    fn set_parent_link(&mut self, child_id: RenderId, parent: Option<RenderId>) {
        self.slab_mut().set_parent(child_id, parent);
    }

    /// Takes the exclusive borrow of the tree for a layout walk, which then acquires nodes one at
    /// a time as it reaches them. See [`TreeLease`].
    pub(crate) fn lease(&mut self) -> TreeLease<'_> {
        self.slab_mut().lease()
    }

    /// [`Self::lease`] with the record its walk commits the transforms of
    /// placed children to.
    pub(crate) fn lease_with_child_transforms(&mut self) -> (TreeLease<'_>, &mut ChildTransforms) {
        self.revision += 1;
        (self.nodes.lease(), &mut self.child_transforms)
    }

    // ========================================================================
    // Basic Operations
    // ========================================================================

    /// Checks if a node exists in the tree.
    #[inline]
    #[must_use]
    pub fn contains(&self, id: RenderId) -> bool {
        self.nodes.contains(id)
    }

    /// Returns the number of nodes in the tree.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns true if the tree is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Returns a reference to a node.
    ///
    /// Returns `None` for a stale id: its node was removed, and its slot
    /// may hold another node under a later generation.
    #[inline]
    #[must_use]
    pub fn get(&self, id: RenderId) -> Option<&RenderNode> {
        self.nodes.get(id)
    }

    /// Returns a mutable reference to a node (generation-checked).
    #[inline]
    pub(crate) fn get_mut(&mut self, id: RenderId) -> Option<&mut RenderNode> {
        self.slab_mut().get_mut(id)
    }

    /// Inserts `node` without a parent and returns its id; the caller links it.
    pub(crate) fn insert(&mut self, node: RenderNode) -> RenderId {
        self.insert_node(node)
    }

    /// The one way a node enters the slab: registers it as an input-region source when
    /// its render object adds regions.
    fn insert_node(&mut self, node: RenderNode) -> RenderId {
        let reports_input_regions = node.reports_input_regions();
        let id = self.slab_mut().insert(node);
        if reports_input_regions {
            self.input_region_sources.insert(id);
        }
        id
    }

    /// The nodes whose render object adds input regions, in no particular order.
    #[inline]
    pub(crate) fn input_region_sources(&self) -> &[RenderId] {
        self.input_region_sources.as_slice()
    }

    /// Inserts a Box protocol render object into the tree (no parent).
    ///
    /// Returns the RenderId of the inserted node.
    ///
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn insert_box(
        &mut self,
        render_object: Box<dyn RenderObject<BoxProtocol>>,
    ) -> RenderId {
        self.insert(RenderNode::new_box(render_object))
    }

    /// Inserts a Sliver protocol render object into the tree (no parent).
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn insert_sliver(
        &mut self,
        render_object: Box<dyn RenderObject<SliverProtocol>>,
    ) -> RenderId {
        self.insert(RenderNode::new_sliver(render_object))
    }

    /// Inserts `node` as the last child of `parent_id`, writing both directions
    /// of the edge and the node's depth. `None` when `parent_id` is not in the
    /// tree.
    ///
    /// The parent may be of either protocol: a sliver child of a box parent is
    /// the viewport's shape, and a box child of a sliver parent is laid out
    /// through the bridge between the two.
    pub(crate) fn insert_child(
        &mut self,
        parent_id: RenderId,
        mut node: RenderNode,
    ) -> Option<RenderId> {
        node.links_mut()
            .set_depth(child_depth(self.get(parent_id)?.depth()));
        let child_id = self.insert_node(node);
        self.slab_mut().set_parent(child_id, Some(parent_id));
        if let Some(parent) = self.get_mut(parent_id) {
            parent.add_child(child_id);
        }
        Some(child_id)
    }

    /// [`Self::insert_child`] of a Box protocol render object.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn insert_box_child(
        &mut self,
        parent_id: RenderId,
        render_object: Box<dyn RenderObject<BoxProtocol>>,
    ) -> Option<RenderId> {
        self.insert_child(parent_id, RenderNode::new_box(render_object))
    }

    /// [`Self::insert_child`] of a Sliver protocol render object.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn insert_sliver_child(
        &mut self,
        parent_id: RenderId,
        render_object: Box<dyn RenderObject<SliverProtocol>>,
    ) -> Option<RenderId> {
        self.insert_child(parent_id, RenderNode::new_sliver(render_object))
    }

    /// Appends `child_id` to `parent_id`'s child list and writes nothing
    /// else: the child's parent link and depth stay as they were.
    ///
    /// Produces the torn shapes (a child list naming a removed node, or
    /// closing a cycle) that the layout walk must survive and that the
    /// edge primitives refuse to build. Never use it to build a real tree.
    #[cfg(feature = "testing")]
    pub(crate) fn append_unlinked_child(&mut self, parent_id: RenderId, child_id: RenderId) {
        if let Some(parent) = self.get_mut(parent_id) {
            parent.add_child(child_id);
        }
    }

    /// Drops `child_id` from `parent_id`: removes it from the parent's
    /// children list AND clears the child's parent link in one call, so the
    /// two directions of an edge are never written independently.
    ///
    /// The method asserts the child's current parent is `parent_id` before
    /// clearing the link and removing it from the child list as one
    /// primitive.
    ///
    /// Both ids must resolve for either link to be cleared: if either is
    /// stale, this is a no-op on BOTH sides. A one-sided clear is the
    /// asymmetry the edge primitives exist to make unrepresentable.
    ///
    /// # Panics (debug only)
    ///
    /// If `child_id`'s current parent is not `parent_id` — the caller's
    /// belief about the tree shape is wrong.
    pub(crate) fn drop_child(&mut self, parent_id: RenderId, child_id: RenderId) {
        if self.get(parent_id).is_none() || self.get(child_id).is_none() {
            return;
        }

        debug_assert_eq!(
            self.parent(child_id),
            Some(parent_id),
            "drop_child: {child_id:?}'s current parent does not match {parent_id:?} — the \
             caller's belief about the tree shape is wrong"
        );

        if let Some(parent) = self.get_mut(parent_id) {
            parent.remove_child(child_id);
        }
        self.set_parent_link(child_id, None);
        self.redepth_subtree(child_id, 0);
    }

    /// Makes `children`, in that order, the whole child list of `parent_id`,
    /// writing both directions of every edge it adds or removes.
    ///
    /// A listed child held by another parent moves here: it leaves that
    /// donor's child list, which the result reports. A current child left
    /// out of `children` becomes a root. Every moved subtree takes the depth
    /// of its new position. Stale ids in `children` are skipped; a stale
    /// `parent_id` makes the call a no-op.
    ///
    /// Callers syncing many parents call this top-down, so a child never
    /// moves under a node that is still its own descendant.
    ///
    /// # Panics (debug only)
    ///
    /// If `children` repeats an id, or names `parent_id` or one of its
    /// ancestors — either would close a cycle.
    pub(crate) fn set_children(
        &mut self,
        parent_id: RenderId,
        children: &[RenderId],
    ) -> ChildrenUpdate {
        let mut update = ChildrenUpdate::default();
        let Some(parent) = self.get(parent_id) else {
            return update;
        };
        if parent.children() == children {
            return update;
        }
        update.changed = true;
        let parent_depth = parent.depth();
        let mut current = self
            .get_mut(parent_id)
            .expect("BUG: the parent resolved above")
            .links_mut()
            .take_children();

        let mut repeated = false;
        for (at, &child_id) in children.iter().enumerate() {
            match self.nodes.set_in_child_list(child_id, true) {
                Some(already) => repeated |= already,
                None => {
                    #[cfg(debug_assertions)]
                    {
                        repeated |= children[..at].contains(&child_id);
                    }
                    #[cfg(not(debug_assertions))]
                    let _ = at;
                }
            }
        }

        for &child_id in &current {
            if self.nodes.in_child_list(child_id) {
                continue;
            }
            if self.parent(child_id) == Some(parent_id) {
                self.set_parent_link(child_id, None);
                self.redepth_subtree(child_id, 0);
                update.membership_changed = true;
            }
        }

        for &child_id in children {
            let _ = self.nodes.set_in_child_list(child_id, false);
        }
        if repeated {
            // Put the old list back before tripping the debug invariant so a caught panic leaves
            // the parent coherent.
            self.get_mut(parent_id)
                .expect("BUG: the parent resolved above and no node was removed since")
                .links_mut()
                .restore_children(current);
            debug_assert!(
                !repeated,
                "set_children: {parent_id:?}'s new child list repeats an id"
            );
            return update;
        }

        current.clear();
        if current.capacity() < children.len() {
            current.reserve_exact(children.len() - current.len());
        }
        for &child_id in children {
            if !self.contains(child_id) {
                continue;
            }
            let slot = current.len();
            current.push(child_id);
            if let Ok(slot) = u16::try_from(slot) {
                self.nodes.set_index_in_parent(child_id, slot);
            }
            let donor = self.parent(child_id);
            if donor == Some(parent_id) {
                continue;
            }
            debug_assert!(
                child_id != parent_id && !self.is_ancestor(child_id, parent_id),
                "set_children: {child_id:?} is {parent_id:?} or one of its ancestors — moving \
                 it under {parent_id:?} would close a cycle"
            );
            if let Some(donor) = donor
                && let Some(donor_node) = self.get_mut(donor)
            {
                donor_node.remove_child(child_id);
                update.donors.push(donor);
            }
            self.set_parent_link(child_id, Some(parent_id));
            self.redepth_subtree(child_id, child_depth(parent_depth));
            update.membership_changed = true;
        }
        if current.spilled() && current.capacity() / 4 > current.len() {
            current.shrink_to_fit();
        }

        self.get_mut(parent_id)
            .expect("BUG: the parent resolved above and no node was removed since")
            .links_mut()
            .restore_children(current);
        update
    }

    /// Re-derives the depths of `root`'s subtree from its parent, for a
    /// subtree whose parent link was written outside the edge primitives
    /// (a relocation's destination edge synchronization).
    pub(crate) fn rederive_subtree_depth(&mut self, root: RenderId) {
        let depth = self
            .parent(root)
            .and_then(|parent| self.get(parent))
            .map_or(0, |parent| child_depth(parent.depth()));
        self.redepth_subtree(root, depth);
    }

    /// Writes `root_depth` to `root` and parent depth + 1 to every
    /// descendant. The edge primitives above are the only writers of depth
    /// after insertion, so the dirty queues' depth sorts see the position a
    /// node holds now, including every node of a moved subtree, and the
    /// layout-mark walk forgets every path that ran through the old edge.
    fn redepth_subtree(&mut self, root: RenderId, root_depth: u16) {
        let Some(node) = self.get_mut(root) else {
            return;
        };
        node.links_mut().set_depth(root_depth);
        if node.children().is_empty() {
            // A freshly mounted node: no walk, no allocation.
            return;
        }
        let next = child_depth(root_depth);
        let mut stack: Vec<_> = node.children().iter().map(|&child| (child, next)).collect();
        while let Some((id, depth)) = stack.pop() {
            let Some(node) = self.get_mut(id) else {
                continue;
            };
            node.links_mut().set_depth(depth);
            if node.children().is_empty() {
                continue;
            }
            let next = child_depth(depth);
            stack.extend(node.children().iter().map(|&child| (child, next)));
        }
    }

    /// Removes a node from the tree.
    ///
    /// Removes a node WITHOUT cascading to descendants.
    ///
    /// Returns what is left of the node, or None if it didn't exist. Descendants
    /// are orphaned in the slab; use [`Self::remove_recursive`] for full
    /// cascade.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn remove_shallow(&mut self, id: RenderId) -> Option<RemovedNode> {
        self.take_node(id, ParentEdge::Detach)
    }

    /// Takes one node out of the slab; `edge` says whether its parent's child
    /// list loses the id now or the caller compacts that list afterwards.
    fn take_node(&mut self, id: RenderId, edge: ParentEdge) -> Option<RemovedNode> {
        if edge == ParentEdge::Detach
            && let Some(parent_id) = self.parent(id)
            && let Some(parent) = self.get_mut(parent_id)
        {
            parent.remove_child(id);
        }

        // Every id of the removed node goes stale: the slot advances its
        // generation, or retires when none is left.
        self.input_region_sources.remove(id);
        self.child_transforms.forget(id);
        self.slab_mut().remove(id)
    }

    /// Drops from `parent_id`'s child list every id that no longer names a
    /// node of this tree, in one pass that keeps the order of the rest: the
    /// compaction [`ParentEdge::Compact`] leaves to its caller. A stale
    /// `parent_id` is a no-op.
    pub(crate) fn drop_removed_children(&mut self, parent_id: RenderId) {
        let Some(parent) = self.get_mut(parent_id) else {
            return;
        };
        let mut children = parent.links_mut().take_children();
        children.retain(|child| self.nodes.contains(*child));
        self.get_mut(parent_id)
            .expect("BUG: the parent read above is still in the tree")
            .links_mut()
            .restore_children(children);
    }

    /// Takes the nodes of `subtree` out of the tree, children before their parent, and appends
    /// what is left of them to `nodes` for the caller to drop after its own bookkeeping. Every id of the subtree
    /// is stale when this returns, and no render object's destructor has run. Returns the
    /// subtree's buffers, emptied, for the next [`Self::collect_subtree`].
    ///
    /// Only the subtree's root has a parent outside it, so only the root's edge is written:
    /// under [`ParentEdge::Detach`] its parent's child list loses it here, and under
    /// [`ParentEdge::Compact`] the list keeps the stale id until the caller's
    /// [`Self::drop_removed_children`] on that parent. A descendant's parent leaves with it.
    ///
    /// Only [`Self::collect_subtree`] makes a [`SubtreeIds`], so the order this relies on is the
    /// walk's, never a caller's; taking it by value spends it, so a stale list cannot be reused.
    pub(crate) fn take_subtree(
        &mut self,
        subtree: SubtreeIds,
        root_edge: ParentEdge,
        nodes: &mut Vec<RemovedNode>,
    ) -> SubtreeBuffers {
        let SubtreeIds { mut members, stack } = subtree;
        // Iterative: the subtree comes collected up front (explicit-stack
        // pre-order with cycle protection), and is removed in REVERSE
        // collection order — in reversed pre-order every child comes
        // before its parent, which preserves the recursive version's
        // child-first removal. Plain recursion here overflowed the
        // 1 MiB Windows main-thread stack on deep chains (the same
        // crash class the pipeline walks hit at ~1000 levels).
        nodes.reserve(members.len());
        if let Some((&root, descendants)) = members.as_slice().split_first() {
            for &node_id in descendants.iter().rev() {
                nodes.extend(self.take_node(node_id, ParentEdge::Compact));
            }
            nodes.extend(self.take_node(root, root_edge));
        }
        members.clear();
        SubtreeBuffers { members, stack }
    }

    /// Removes a node and all its descendants.
    ///
    /// Returns the number of nodes removed. The whole subtree leaves the
    /// tree before the first destructor runs, children's destructors before
    /// their parent's; a destructor that panics leaves the rest to drop
    /// during the unwind, as std drops a `Vec`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn remove_recursive(&mut self, id: RenderId) -> usize {
        let mut nodes = Vec::new();
        self.take_subtree(
            self.collect_subtree(id, SubtreeBuffers::default()),
            ParentEdge::Detach,
            &mut nodes,
        );
        let count = nodes.len();
        drop(nodes);
        count
    }

    /// Ages the slot the next insert takes to the last generation an id can
    /// carry, so a test reaches generation exhaustion without `u32::MAX`
    /// removals. `false` when no slot is free.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn age_next_free_slot_for_test(&mut self) -> bool {
        self.slab_mut().age_free_head()
    }

    /// Clears all nodes from the tree.
    ///
    /// Every id minted before is stale afterwards: each slot advances its
    /// generation, or retires when none is left, so no id aliases a node
    /// inserted after the clear. The tree is empty before the first
    /// destructor runs.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn clear(&mut self) {
        self.input_region_sources.clear();
        self.child_transforms.clear();
        let nodes = self.slab_mut().take_all();
        drop(nodes);
    }

    // ========================================================================
    // Tree Navigation
    // ========================================================================

    /// Returns the parent ID of a node.
    #[inline]
    #[must_use]
    pub fn parent(&self, id: RenderId) -> Option<RenderId> {
        self.nodes.parent(id)
    }

    /// Returns a node and its parent ID in one slab lookup.
    #[inline]
    #[must_use]
    pub(crate) fn get_with_parent(&self, id: RenderId) -> Option<(&RenderNode, Option<RenderId>)> {
        self.nodes.get_with_parent(id)
    }

    /// Returns a mutable node and its parent ID in one slab lookup.
    #[inline]
    #[must_use]
    pub(crate) fn get_mut_with_parent(
        &mut self,
        id: RenderId,
    ) -> Option<(&mut RenderNode, Option<RenderId>)> {
        self.slab_mut().get_mut_with_parent(id)
    }

    /// `true` when `id` is a current node with no parent.
    #[inline]
    #[must_use]
    pub fn is_root(&self, id: RenderId) -> bool {
        self.contains(id) && self.parent(id).is_none()
    }

    /// Returns the children IDs of a node.
    #[inline]
    pub fn children(&self, id: RenderId) -> &[RenderId] {
        self.get(id).map_or(&[], super::node::RenderNode::children)
    }

    /// Where `child` sits in `parent`'s child list, `None` when it is not there or either id is
    /// stale. Constant time while the child stays where it was last found: the child's header
    /// keeps that position as a hint, checked against the list on every call, and a scan of the
    /// list refreshes it after an edit moved the child. A position past `u16::MAX` is not kept,
    /// so a list that long is scanned.
    pub(crate) fn child_index(&self, parent: RenderId, child: RenderId) -> Option<usize> {
        let children = self.children(parent);
        let hint = usize::from(self.nodes.index_in_parent(child)?);
        if children.get(hint) == Some(&child) {
            return Some(hint);
        }
        let index = children.iter().position(|&listed| listed == child)?;
        if let Ok(slot) = u16::try_from(index) {
            self.nodes.set_index_in_parent(child, slot);
        }
        Some(index)
    }

    /// The transform the parent of `child` (`id`) placed it under, about the
    /// child's own origin, as a map of the plane; `None` where it only
    /// offset it. Costs one flag test for a child without one.
    #[inline]
    pub(crate) fn child_transform(&self, id: RenderId, child: &RenderNode) -> Option<Matrix4> {
        self.child_transforms.of(id, child)
    }

    /// The map from `child`'s space into `parent`'s, as `parent` draws it in
    /// `slot`: the parent's own paint transform with the child's offset, then
    /// the transform the child was placed under. `content` stands in for the
    /// parent's paint transform where a motion track moves its content.
    ///
    /// The one composition of this step. A layer is drawn on the plane of the
    /// one around it and keeps no depth for it, so each part is the map its
    /// matrix makes of the plane ([`Matrix4::flattened`], ADR-0437).
    ///
    /// `None` when `parent` has **not been laid out**, which is not "no
    /// transform": see `RenderNode::paint_step`.
    pub(crate) fn child_step(
        &self,
        parent: &RenderNode,
        slot: usize,
        (child_id, child): (RenderId, &RenderNode),
        content: Option<Matrix4>,
    ) -> Option<Matrix4> {
        let offset = child.offset();
        let step = match content {
            Some(content) => content.flattened() * Matrix4::translation(offset.dx, offset.dy, 0.0),
            None => parent.paint_step(slot, offset)?,
        };
        Some(match self.child_transform(child_id, child) {
            Some(placed_under) => step * placed_under,
            None => step,
        })
    }

    /// How many nodes of the tree are placed under a transform.
    #[cfg(test)]
    pub(crate) fn child_transform_count(&self) -> usize {
        self.child_transforms.len()
    }

    /// Returns the depth of a node in the tree.
    #[inline]
    pub fn depth(&self, id: RenderId) -> Option<u16> {
        self.get(id).map(super::node::RenderNode::depth)
    }

    /// Collects `root_id` plus every transitive descendant in
    /// **DFS pre-order** (parent before children; children visited in
    /// stored order). Returns an empty `Vec` if `root_id` is not in
    /// the tree.
    ///
    /// # Use case
    ///
    /// `PipelineOwner::reassemble` and subtree removal walk the
    /// result; neither needs the nodes borrowed, only their ids.
    ///
    /// # Implementation
    ///
    /// Iterative DFS with an explicit `Vec` stack so deep trees do
    /// not overflow Rust's call stack (the layout walk has no other
    /// depth limit beyond the pipeline's own layout-cycle guard).
    /// Children are pushed in reverse so they pop in stored order —
    /// preserves pre-order with children-left-to-right.
    ///
    /// # Cycle protection
    ///
    /// Carries a `visited` `HashSet<RenderId>` to short-circuit on
    /// repeated ids. Without this guard, a malformed tree containing
    /// a parent / child cycle (which `RenderNode::add_child` does not
    /// prevent) would loop forever — repeatedly re-pushing the cycle's
    /// nodes onto `stack` while `out` grows unbounded → hang / OOM. The
    /// visited-set short-circuit terminates the walk on the first
    /// repeated id and produces a deduplicated `Vec<RenderId>` suitable
    /// for callers that need each id once (pairwise
    /// uniqueness). The cyclic edge itself is silently dropped; full
    /// [`RenderError::LayoutCycle`](crate::error::RenderError::LayoutCycle)
    /// reporting happens elsewhere, in the pipeline's layout-cycle
    /// guard — this fix is the minimum-disruption termination guard
    /// so the walk does not regress on cycles vs
    /// the prior stack-overflow failure mode.
    ///
    /// # Complexity
    ///
    /// O(N) where N is the subtree node count. Single pass; each
    /// node's `children()` slice is borrowed once, and `visited` is a
    /// [`SlotSet`], O(1) per id with no hashing.
    #[must_use]
    pub fn collect_subtree_ids(&self, root_id: RenderId) -> Vec<RenderId> {
        self.collect_subtree(root_id, SubtreeBuffers::default())
            .members
            .as_slice()
            .to_vec()
    }

    /// [`Self::collect_subtree_ids`], for a caller that also asks membership of the ids.
    ///
    /// The walk fills `buffers`, which a caller that removes subtrees often keeps between
    /// removals (the [`SubtreeBuffers`] that [`Self::take_subtree`] hands back), so a removal
    /// allocates nothing once they have grown to its subtree.
    pub(crate) fn collect_subtree(&self, root_id: RenderId, buffers: SubtreeBuffers) -> SubtreeIds {
        let SubtreeBuffers {
            mut members,
            mut stack,
        } = buffers;
        members.clear();
        stack.clear();
        // A missing root collects nothing, as the other walks answer `None` for it (`depth()`);
        // the caller checks before doing further work with the result.
        if self.get(root_id).is_some() {
            stack.push(root_id);
        }
        while let Some(id) = stack.pop() {
            // A stale id pushes no children, so it cannot loop and stays out of the set.
            let Some(node) = self.get(id) else {
                continue;
            };
            // An id already visited is skipped, which breaks a cycle: without this, A → B → A
            // pushes A onto the stack forever.
            if !members.insert(id) {
                continue;
            }
            // Reverse-push so the leftmost child pops first,
            // preserving pre-order with children-in-stored-order.
            stack.extend(node.children().iter().rev().copied());
        }
        SubtreeIds { members, stack }
    }

    /// Checks if `ancestor` is an ancestor of `descendant`.
    fn is_ancestor(&self, ancestor: RenderId, descendant: RenderId) -> bool {
        let mut current = self.parent(descendant);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.parent(id);
        }
        false
    }

    // ========================================================================
    // Iteration
    // ========================================================================

    /// Returns an iterator over all node IDs.
    pub fn ids(&self) -> impl Iterator<Item = RenderId> + '_ {
        self.nodes.iter().map(|(id, _)| id)
    }

    /// Returns an iterator over all nodes.
    pub fn nodes(&self) -> impl Iterator<Item = &RenderNode> + '_ {
        self.nodes.iter().map(|(_, node)| node)
    }

    /// Returns an iterator over (RenderId, &RenderNode) pairs.
    pub fn iter(&self) -> impl Iterator<Item = (RenderId, &RenderNode)> + '_ {
        self.nodes.iter()
    }

    /// Drops empty layout-cache allocations across all live nodes.
    pub(crate) fn release_empty_layout_caches(&mut self) {
        for node in self.nodes.values_mut() {
            node.release_empty_layout_cache();
        }
    }
}

// RenderTree is deliberately `!Send + !Sync`.
//
// `RenderObject<P>`/`RenderSliver`/`ParentData` no longer require
// `Send + Sync` (traits/render_object.rs, traits/render_sliver.rs,
// parent_data.rs) -- a render tree belongs to exactly one
// `PipelineOwner`, checked out through exactly one `PipelineCell` on
// exactly one thread, so there is no cross-thread mutable access left to
// guard. `Box<dyn RenderObject<P>>` auto-propagates `!Send`/`!Sync` up
// through `RenderNode`/`NodeSlab` to `RenderTree` itself -- no
// `unsafe impl` needed in either direction; Rust's auto-trait
// non-derivation does the right thing.
//
// See `crates/flui-rendering/ARCHITECTURE.md` for the rationale.

/// What a removal does to the child list of the removed node's parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParentEdge {
    /// The parent's list loses the id at once: a scan and a shift of the
    /// list, so `k` removals from one parent of `n` children cost `O(k·n)`.
    Detach,
    /// The parent's list keeps the stale id until
    /// [`RenderTree::drop_removed_children`] compacts it, once for any number
    /// of removals. Until then the list names a removed node, so a walk of
    /// it in between must skip every id the tree no longer holds, as
    /// `collect_subtree` does.
    Compact,
}

/// The emptied buffers of a [`SubtreeIds`], which [`RenderTree::take_subtree`] hands back so
/// the next [`RenderTree::collect_subtree`] reuses their capacity.
#[derive(Debug, Default)]
pub(crate) struct SubtreeBuffers {
    members: SlotSet<RenderId>,
    stack: Vec<RenderId>,
}

#[cfg(test)]
impl SubtreeBuffers {
    /// The ids both buffers have room for, 0 once they hold no memory.
    pub(crate) fn capacity(&self) -> usize {
        self.members.capacity() + self.stack.capacity()
    }
}

/// The live ids of one subtree, as one walk of [`RenderTree::collect_subtree`] found them: in
/// pre-order, children in their stored order, each once.
#[derive(Debug)]
pub(crate) struct SubtreeIds {
    members: SlotSet<RenderId>,
    /// The walk's work stack, empty once it ends, kept for the next walk.
    stack: Vec<RenderId>,
}

impl SubtreeIds {
    /// The ids as a set, which [`SlotSet::as_slice`] lists in the walk's order.
    pub(crate) fn members(&self) -> &SlotSet<RenderId> {
        &self.members
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use flui_foundation::Leaf;
    use flui_foundation::geometry::Size;
    use static_assertions::assert_not_impl_any;

    use super::*;
    use crate::storage::EnterRefusal;
    use crate::{context::BoxLayoutContext, parent_data::BoxParentData, traits::RenderBox};

    // `RenderTree` stores `Box<dyn RenderObject>`, and `RenderObject` dropped
    // its `Send + Sync` supertrait bound as part of the `PipelineCell` port —
    // a stray `unsafe impl Send`/`Sync` reappearing here would let a
    // `RenderTree` (and the `!Send` objects inside it) cross threads under
    // this crate's own nose. Pinned `!Send + !Sync`.
    assert_not_impl_any!(RenderTree: Send, Sync);

    #[test]
    fn lease_refuses_a_double_enter_and_a_non_child_edge() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let child = tree.insert_box_child(root, make_leaf()).expect("child");
        let grandchild = tree
            .insert_box_child(child, make_leaf())
            .expect("grandchild");
        let stranger = tree.insert_box(make_leaf());

        let lease = tree.lease();
        assert_eq!(lease.parent(child), Some(root));
        assert_ne!(
            lease.parent(grandchild),
            Some(root),
            "a grandchild is not a child"
        );
        assert_ne!(lease.parent(stranger), Some(root));
        assert_ne!(
            lease.parent(root),
            Some(child),
            "a parent is not its child's child"
        );

        let entered = lease.enter(child).expect("BUG: the child is live");
        assert_eq!(
            lease.enter(child).err(),
            Some(EnterRefusal::InFlight),
            "a second enter is refused"
        );
        assert_eq!(
            lease.parent(grandchild),
            Some(child),
            "headers read while the node is entered"
        );
        drop(entered);
        assert!(
            lease.enter(child).is_ok(),
            "dropping the entry clears the bit"
        );
    }

    #[test]
    fn child_index_follows_an_edit_that_moves_the_child() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let first = tree.insert_box_child(root, make_leaf()).expect("first");
        let second = tree.insert_box_child(root, make_leaf()).expect("second");
        let third = tree.insert_box_child(root, make_leaf()).expect("third");
        let stranger = tree.insert_box(make_leaf());

        assert_eq!(tree.child_index(root, third), Some(2));
        assert_eq!(tree.child_index(root, first), Some(0));
        assert_eq!(tree.child_index(root, stranger), None, "not a child");
        assert_eq!(tree.child_index(first, third), None, "not its child");

        drop(tree.remove_shallow(first).expect("first removed"));
        assert_eq!(
            tree.child_index(root, third),
            Some(1),
            "a stale hint rescans"
        );
        assert_eq!(
            tree.nodes.index_in_parent(third),
            Some(1),
            "and writes the place it found back as the hint"
        );
        assert_eq!(
            tree.child_index(root, first),
            None,
            "a removed id is nowhere"
        );

        let _ = tree.set_children(root, &[third, second]);
        assert_eq!(tree.child_index(root, third), Some(0));
        assert_eq!(tree.child_index(root, second), Some(1));
    }

    #[test]
    fn a_removed_nodes_transform_leaves_with_it() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let kept = tree.insert_box_child(root, make_leaf()).expect("kept");
        let removed = tree.insert_box_child(root, make_leaf()).expect("removed");
        let below = tree.insert_box_child(removed, make_leaf()).expect("below");
        let doubled = Matrix4::scaling(2.0, 2.0, 1.0);
        {
            let (lease, transforms) = tree.lease_with_child_transforms();
            for id in [kept, removed, below] {
                let entered = lease.enter(id).expect("BUG: the node is live");
                transforms.write(id, entered.node(), Some(doubled));
            }
        }
        assert_eq!(tree.child_transform_count(), 3);

        drop(tree.remove_shallow(removed).expect("removed"));
        assert_eq!(tree.child_transform_count(), 2, "one node");
        assert_eq!(
            tree.remove_recursive(root),
            2,
            "the root and the child it kept"
        );
        assert_eq!(tree.child_transform_count(), 1, "a subtree");
        tree.clear();
        assert_eq!(tree.child_transform_count(), 0, "the whole tree");
    }

    #[test]
    fn lease_header_edge_follows_a_reparent() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let a = tree.insert_box_child(root, make_leaf()).expect("a");
        let b = tree.insert_box_child(root, make_leaf()).expect("b");
        let moved = tree.insert_box_child(a, make_leaf()).expect("moved");
        let _ = tree.set_children(b, &[moved]);

        let lease = tree.lease();
        assert_eq!(lease.parent(moved), Some(b));
        assert_ne!(lease.parent(moved), Some(a));
    }

    #[test]
    fn lease_resolves_no_id_of_a_removed_node() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let child = tree.insert_box_child(root, make_leaf()).expect("child");
        drop(tree.remove_shallow(child).expect("removed"));
        let reused = tree
            .insert_box_child(root, make_leaf())
            .expect("reused slot");

        let lease = tree.lease();
        assert_eq!(
            lease.enter(child).err(),
            Some(EnterRefusal::Missing),
            "the old id fails resolution"
        );
        assert_ne!(lease.parent(child), Some(root));
        assert!(lease.enter(reused).is_ok());
        assert_eq!(lease.parent(reused), Some(root));
    }

    #[test]
    fn lease_resolves_no_id_of_a_retired_slot() {
        let mut tree = RenderTree::new();
        let parent = tree.insert_box(make_leaf());
        let first = tree.insert_box_child(parent, make_leaf()).expect("first");
        drop(tree.remove_shallow(first).expect("first removed"));
        assert!(tree.age_next_free_slot_for_test(), "a slot is free");
        let last = tree.insert_box_child(parent, make_leaf()).expect("last");
        let removed = flui_foundation::panic::catch(|| tree.remove_shallow(last).is_some());
        let next = tree.insert_box_child(parent, make_leaf()).expect("next");

        let lease = tree.lease();
        assert_eq!(
            lease.enter(last).err(),
            Some(EnterRefusal::Missing),
            "the last id names no node and claims nothing"
        );
        assert_ne!(lease.parent(last), Some(parent));
        assert_eq!(
            lease.enter(last).err(),
            Some(EnterRefusal::Missing),
            "a refused id leaves no bit behind"
        );
        assert!(lease.enter(next).is_ok());
        assert!(matches!(removed, Ok(true)), "the last id is removed");
    }

    /// Minimal leaf stub — concrete objects live in `flui_objects`.
    /// This test only needs "something with RenderObject<BoxProtocol>" to
    /// exercise the slab slot / generation / ABA mechanics.
    #[derive(Debug, Default)]
    struct LeafStub;
    impl flui_foundation::inspect::Inspect for LeafStub {
        fn kind(&self) -> &'static str {
            "LeafStub"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for LeafStub {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(Size::new(10.0, 10.0))
        }
        fn paint(&self, _ctx: &mut crate::context::PaintContext<'_, Leaf>) {}
    }

    fn make_leaf() -> Box<dyn RenderObject<BoxProtocol>> {
        Box::new(LeafStub)
    }

    /// After a slot is freed and reused, the old id is stale everywhere
    /// (get/get_mut/contains/remove/subtree) and the new id works: a bare
    /// index would alias the new occupant.
    #[test]
    fn stale_id_does_not_alias_reused_slot() {
        let mut tree = RenderTree::new();
        let old = tree.insert_box(make_leaf());
        assert!(tree.contains(old));

        // Free the slot, then re-occupy it.
        assert!(tree.remove_shallow(old).is_some());
        let new = tree.insert_box(make_leaf());
        assert_eq!(
            new.index(),
            old.index(),
            "test precondition: the slab must reuse the freed slot"
        );
        assert_ne!(old, new, "generation bump must distinguish the ids");

        // Old id is stale on every accessor.
        assert!(!tree.contains(old));
        assert!(tree.get(old).is_none());
        assert!(tree.get_mut(old).is_none());
        assert!(tree.remove_shallow(old).is_none());

        // New id is live.
        assert!(tree.contains(new));
        assert!(tree.get(new).is_some());
    }

    // ========================================================================
    // get_subtree_mut
    // ========================================================================

    // ========================================================================
    // collect_subtree_ids
    // ========================================================================

    /// The set a subtree walk returns holds exactly the ids it lists, whether the tree is whole,
    /// cyclic, lists a child twice or names a removed node; the order and the removal are pinned
    /// through the public API in `tests/subtree_removal.rs`.
    #[test]
    fn a_subtree_walk_sets_exactly_the_ids_it_lists() {
        #[derive(Clone, Copy, Debug)]
        enum Shape {
            Whole,
            Cycle,
            DuplicateChild,
            StaleChild,
        }
        for shape in [
            Shape::Whole,
            Shape::Cycle,
            Shape::DuplicateChild,
            Shape::StaleChild,
        ] {
            let mut tree = RenderTree::new();
            let root = tree.insert_box(make_leaf());
            let a = tree
                .insert_box_child(root, make_leaf())
                .expect("live parent");
            let a1 = tree.insert_box_child(a, make_leaf()).expect("live parent");
            let b = tree
                .insert_box_child(root, make_leaf())
                .expect("live parent");
            match shape {
                Shape::Whole => {}
                Shape::Cycle => tree.append_unlinked_child(a1, root),
                Shape::DuplicateChild => tree.append_unlinked_child(root, b),
                Shape::StaleChild => {
                    let gone = tree.insert_box_child(a, make_leaf()).expect("live parent");
                    assert_eq!(tree.remove_recursive(gone), 1);
                    tree.append_unlinked_child(a, gone);
                }
            }

            let subtree = tree.collect_subtree(root, SubtreeBuffers::default());
            assert_eq!(subtree.members().as_slice(), [root, a, a1, b], "{shape:?}");
            for id in [root, a, a1, b] {
                assert!(subtree.members().contains(id), "{shape:?}: {id:?}");
            }
        }
    }

    // ========================================================================
    // drop_child / set_children
    // ========================================================================

    /// Adopting a node's own ancestor would close a cycle and is rejected.
    #[test]
    // Debug-only: the guard compiles out in release, where `#[should_panic]`
    // would otherwise report "did not panic as expected".
    #[cfg(debug_assertions)]
    #[should_panic(expected = "close a cycle")]
    fn set_children_rejects_a_cycle() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let child = tree.insert_box_child(root, make_leaf()).unwrap();

        // `root` is already `child`'s ancestor; moving `root` under
        // `child` would close a cycle.
        let _ = tree.set_children(child, &[root]);
    }

    /// Re-adopting a subtree whose deepest leaf sits at the last representable
    /// depth succeeds: only a node with children derives a child depth.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "65 535 nodes deep, hours under Miri; the depth arithmetic it checks has no unsafe, and the shallow re-adoption tests run the same storage under it"
    )]
    fn readopting_a_subtree_down_to_the_last_depth_does_not_overflow() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let top = tree
            .insert_box_child(root, make_leaf())
            .expect("live parent");
        let mut leaf = top;
        while tree.depth(leaf) != Some(u16::MAX) {
            leaf = tree
                .insert_box_child(leaf, make_leaf())
                .expect("live parent");
        }

        tree.drop_child(root, top);
        let _ = tree.set_children(root, &[top]);

        assert_eq!(tree.depth(top), Some(1));
        assert_eq!(tree.depth(leaf), Some(u16::MAX));
    }

    #[test]
    fn set_children_reorders_adopts_detaches_and_refreshes_position_hints() {
        let mut tree = RenderTree::new();
        let root = tree.insert_box(make_leaf());
        let donor = tree.insert_box(make_leaf());
        let children: Vec<RenderId> = (0..16)
            .map(|_| tree.insert_box_child(root, make_leaf()).expect("child"))
            .collect();
        let adopted = tree.insert_box_child(donor, make_leaf()).expect("adopted");
        let stale = tree.insert_box(make_leaf());
        assert!(tree.remove_shallow(stale).is_some());

        let reversed: Vec<RenderId> = children.iter().rev().copied().collect();
        let pure_reorder = tree.set_children(root, &reversed);
        assert!(pure_reorder.changed);
        assert!(!pure_reorder.membership_changed);
        assert_eq!(pure_reorder.donors.as_slice(), &[]);
        for (expected_slot, &id) in reversed.iter().enumerate() {
            assert_eq!(
                tree.nodes.index_in_parent(id),
                Some(u16::try_from(expected_slot).expect("small slot")),
                "reorder stamps each child's position hint immediately"
            );
            assert!(!tree.nodes.in_child_list(id));
        }

        let mixed = [reversed[0], adopted, stale, reversed[5]];
        let edited = tree.set_children(root, &mixed);
        assert!(edited.changed);
        assert!(edited.membership_changed);
        assert_eq!(edited.donors.as_slice(), [donor]);
        assert_eq!(tree.children(root), [reversed[0], adopted, reversed[5]]);
        assert_eq!(tree.parent(adopted), Some(root));
        assert_eq!(tree.parent(reversed[1]), None);
        assert_eq!(tree.depth(reversed[1]), Some(0));
    }
}
