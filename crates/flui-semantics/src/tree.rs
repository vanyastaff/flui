//! SemanticsTree - Slab-based storage for semantics nodes
//!
//! This module provides the SemanticsTree struct for managing the accessibility
//! tree: slab storage, parent/child links, and the cascading [`SemanticsTree::remove`].

use flui_foundation::SemanticsId;
use flui_foundation::ShortSort as _;
use flui_foundation::geometry::{Offset, Rect};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use slab::Slab;
use smallvec::SmallVec;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use crate::identity::AccessibilityNodeId;
use crate::node::SemanticsNode;

/// The most dirty ids [`SemanticsTree::mark_all_clean`] keeps room for: a
/// frame that changes a few nodes reuses the set, and one grown by a full
/// republish of a large tree is let go.
const KEPT_DIRTY_ROOM: usize = 256;

// ============================================================================
// SEMANTICS TREE
// ============================================================================

/// The most refused edits a tree keeps for its owner's next report: a wrong assembly can refuse one
/// for every node, and the first few name what is wrong.
const REFUSED_EDITS_KEPT: usize = 8;

/// An edit a [`SemanticsTree`] refused, a defect of the assembly that asked for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RefusedEdit {
    /// A child given to a node put in the tree was left out: it is missing, has a parent or is
    /// above the node.
    ChildLeftOut {
        /// The node the child was given to.
        parent: SemanticsId,
        /// The child left out.
        child: SemanticsId,
    },
    /// A link was not made: the child is the parent, or above it.
    CyclicLink {
        /// The node that was to be the parent.
        parent: SemanticsId,
        /// The node that was to be its child.
        child: SemanticsId,
    },
    /// Nothing was removed: a cycle, or a child of two parents, lies below the node.
    CycleBelow {
        /// The node that was to go with everything below it.
        node: SemanticsId,
    },
}

impl std::fmt::Display for RefusedEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ChildLeftOut { parent, child } => write!(
                f,
                "{child:?} was left out of {parent:?}: it is missing, has a parent or is above it"
            ),
            Self::CyclicLink { parent, child } => {
                write!(
                    f,
                    "{child:?} is not put under {parent:?}: it is the node or above it"
                )
            }
            Self::CycleBelow { node } => {
                write!(
                    f,
                    "{node:?} is not removed: a node below it is reached twice"
                )
            }
        }
    }
}

/// SemanticsTree - Slab-based storage for accessibility nodes.
///
/// This is the fifth of FLUI's five trees, the Semantics
/// tree used for accessibility services (screen readers, voice control, etc.).
///
/// # Architecture
///
/// ```text
/// SemanticsTree
///   ├─ nodes: Slab<SemanticsNode>  (direct storage)
///   └─ root: Option<SemanticsId>
/// ```
///
/// # Thread Safety
///
/// Tree mutation and detached action delivery belong to one owner thread.
/// The cross-thread handoff is the published [`crate::TreeUpdate`] (ADR-0082).
///
/// # Example
///
/// ```rust
/// use flui_semantics::{SemanticsNode, SemanticsRole, SemanticsTree};
///
/// let mut tree = SemanticsTree::new();
///
/// // Insert semantics node
/// let mut node = SemanticsNode::new();
/// node.config_mut().set_label("Submit");
/// node.config_mut().set_role(SemanticsRole::Button);
/// let id = tree.insert(node);
///
/// // Access node
/// let node = tree.get(id).unwrap();
/// assert_eq!(node.label(), Some("Submit"));
/// ```
#[derive(Debug)]
pub struct SemanticsTree {
    /// Per-tree authority for detached geometry snapshots, minted on first
    /// request and dropped by any change; never copied with a node.
    memberships: RefCell<FxHashMap<SemanticsId, Rc<()>>>,
    /// Slab storage for SemanticsNodes (0-based indexing internally)
    nodes: Slab<SemanticsNode>,

    /// Root SemanticsNode ID (None if tree is empty)
    root: Option<SemanticsId>,

    /// The (superset of) dirty node ids, maintained at every seam that can
    /// flip a node's dirty bit ([`Self::insert`], [`Self::get_mut`],
    /// [`Self::iter_mut`], [`Self::remove_shallow`], [`Self::clear`],
    /// [`Self::mark_all_dirty`], [`Self::mark_all_clean`]).
    ///
    /// This is what makes [`Self::has_dirty_nodes`] O(1) — and, as a set
    /// rather than the earlier plain counter, what makes *iterating* the
    /// dirty nodes ([`Self::dirty_ids`]) O(dirty) instead of an O(arena)
    /// filter scan.
    ///
    /// Deliberately a superset, not an exact set: handing out
    /// `&mut SemanticsNode` (via [`Self::get_mut`] / [`Self::iter_mut`])
    /// counts the node as dirty *at the borrow*, so nothing the caller does
    /// through the borrow can under-count. Over-counting is self-healing —
    /// a member whose bit turns out clean is skipped by consumers and the
    /// set resets via [`Self::mark_all_clean`].
    dirty: FxHashSet<SemanticsId>,

    /// Arena ids per stable [`AccessibilityNodeId`] value, for O(1)
    /// stable-identity lookups ([`Self::find_by_accessibility_id`],
    /// [`Self::is_accessibility_id_live`]). Almost always one entry per id;
    /// a hand-built tree can alias two nodes onto one render identity, so
    /// the value is a list and the unique-lookup reports the ambiguity by
    /// returning `None`.
    stable_index: FxHashMap<u64, SmallVec<[SemanticsId; 1]>>,

    /// Authored region nodes (`NodeSource::Region` / `PartlyReached`) indexed
    /// by hosting `RenderId`, kept in ascending [`SemanticsId`] order so agent
    /// hit-path actionability resolves hosted regions in `O(path.len())`
    /// instead of scanning the entire slab.
    hosted_regions: FxHashMap<flui_foundation::RenderId, SmallVec<[SemanticsId; 2]>>,

    /// How many stable identities more than one live node publishes under:
    /// kept with the index, so the publish path refuses an aliased tree in
    /// O(1) instead of scanning it.
    aliased_identities: usize,

    /// Stable identities removed from the arena since the last
    /// [`Self::take_removed_accessibility_ids`] drain — how the publish
    /// path prunes its adapter mirror in O(removed) instead of sweeping
    /// every live node per flush. Drained (and thus bounded) by every
    /// publish; grows only while no publisher is attached, in which case
    /// the arena itself is the caller's to manage.
    removed_stable: Vec<u64>,

    /// Set once a caller obtains `&mut SemanticsNode` directly (`get_mut`,
    /// `iter_mut`) or inserts/replaces a node with pre-populated parent/child
    /// links. While `false`, `child.parent()` is the exact inverse of every
    /// parent's `children` list, so `add_child` appends in `O(1)` without a
    /// linear duplicate scan.
    unchecked_edges: bool,

    /// The first [`REFUSED_EDITS_KEPT`] edits refused and not yet reported.
    refused: Vec<RefusedEdit>,
}

impl SemanticsTree {
    /// Creates a new empty SemanticsTree.
    pub fn new() -> Self {
        Self {
            memberships: RefCell::default(),
            nodes: Slab::new(),
            root: None,
            dirty: FxHashSet::default(),
            stable_index: FxHashMap::default(),
            hosted_regions: FxHashMap::default(),
            aliased_identities: 0,
            removed_stable: Vec::new(),
            unchecked_edges: false,
            refused: Vec::new(),
        }
    }

    /// Creates a SemanticsTree with pre-allocated capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            memberships: RefCell::new(FxHashMap::with_capacity_and_hasher(capacity, FxBuildHasher)),
            nodes: Slab::with_capacity(capacity),
            root: None,
            dirty: FxHashSet::default(),
            stable_index: FxHashMap::default(),
            hosted_regions: FxHashMap::default(),
            aliased_identities: 0,
            removed_stable: Vec::new(),
            unchecked_edges: false,
            refused: Vec::new(),
        }
    }

    // ========== Root Management ==========

    /// Get the root SemanticsNode ID.
    #[inline]
    pub fn root(&self) -> Option<SemanticsId> {
        self.root
    }

    /// Set the root SemanticsNode ID.
    ///
    /// Changing which node is the root is a published-state change even
    /// when no node's content moved — the flush path detects the identity
    /// transition and escalates to a self-contained full update, but only
    /// if its dirty gate lets it run at all. So a *changed* root marks the
    /// new root node dirty; re-setting the same root stays free.
    pub fn set_root(&mut self, root: Option<SemanticsId>) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.memberships.get_mut().clear();
        if let Some(id) = root {
            self.mark_dirty(id);
        }
    }

    // ========== Basic Operations ==========

    /// Checks if a SemanticsNode exists in the tree.
    #[inline]
    pub fn contains(&self, id: SemanticsId) -> bool {
        self.nodes.contains(id.get() - 1)
    }

    /// Returns the number of SemanticsNodes in the tree.
    #[inline]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Returns true if the tree is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Inserts a SemanticsNode into the tree.
    ///
    /// Returns the SemanticsId of the inserted node.
    ///
    /// # Slab Offset Pattern
    ///
    /// Applies +1 offset: `nodes.insert()` returns 0 → `SemanticsId(1)`
    ///
    /// # Example
    ///
    /// ```rust
    /// use flui_semantics::{SemanticsNode, SemanticsTree};
    ///
    /// let mut tree = SemanticsTree::new();
    /// let node = SemanticsNode::new();
    /// let id = tree.insert(node);
    /// ```
    pub fn insert(&mut self, node: SemanticsNode) -> SemanticsId {
        if node.parent().is_some() || !node.children().is_empty() {
            self.unchecked_edges = true;
        }
        let is_dirty = node.is_dirty();
        let stable = node.accessibility_id();
        let host = node.hosted_region().map(|(host, _)| host);
        let slab_index = self.nodes.insert(node);
        let id = SemanticsId::new(slab_index + 1); // +1 offset
        if is_dirty {
            self.dirty.insert(id);
        }
        if let Some(stable) = stable {
            self.index_stable(stable.as_u64(), id);
        }
        if let Some(host) = host {
            self.index_hosted_region(host, id);
        }
        id
    }

    fn index_hosted_region(&mut self, host: flui_foundation::RenderId, id: SemanticsId) {
        let entries = self.hosted_regions.entry(host).or_default();
        if let Err(pos) = entries.binary_search(&id) {
            entries.insert(pos, id);
        }
    }

    fn forget_hosted_region(&mut self, host: flui_foundation::RenderId, id: SemanticsId) {
        if let Some(entries) = self.hosted_regions.get_mut(&host) {
            if let Ok(pos) = entries.binary_search(&id) {
                entries.remove(pos);
            }
            if entries.is_empty() {
                self.hosted_regions.remove(&host);
            }
        }
    }

    /// Live region nodes hosted by `host`, in ascending [`SemanticsId`] order.
    pub(crate) fn hosted_regions_of(&self, host: flui_foundation::RenderId) -> &[SemanticsId] {
        self.hosted_regions
            .get(&host)
            .map_or(&[], SmallVec::as_slice)
    }

    /// Adds one arena id to the stable index, counting the identity as
    /// aliased when a second live node publishes under it.
    fn index_stable(&mut self, raw: u64, id: SemanticsId) {
        let entries = self.stable_index.entry(raw).or_default();
        entries.push(id);
        if entries.len() == 2 {
            self.aliased_identities += 1;
        }
    }

    /// Whether two live nodes publish under one stable identity. Only a
    /// full publish can tell whether both are rooted, so the publish path
    /// takes it while this holds.
    pub(crate) fn has_aliased_identities(&self) -> bool {
        self.aliased_identities != 0
    }

    /// Whether every node of the arena publishes under an identity no other
    /// one has. With edges only the tree's operations made
    /// ([`Self::has_unchecked_edges`]), the rooted nodes are then a tree an
    /// adapter can be told of change by change.
    pub(crate) fn every_node_is_addressable(&self) -> bool {
        self.aliased_identities == 0 && self.stable_index.len() == self.nodes.len()
    }

    /// Whether the nodes in `rooted` publish under distinct stable
    /// identities, which AccessKit requires. An unattached node sharing an
    /// identity is never published, so only the rooted set counts, and it is
    /// walked only while some identity is aliased.
    pub(crate) fn rooted_identities_are_unique(&self, rooted: &[SemanticsId]) -> bool {
        if !self.has_aliased_identities() {
            return true;
        }
        let mut seen = FxHashSet::default();
        rooted
            .iter()
            .filter_map(|&id| self.get(id)?.accessibility_id())
            .all(|stable| seen.insert(stable.as_u64()))
    }

    /// Returns a reference to a SemanticsNode.
    ///
    /// # Slab Offset Pattern
    ///
    /// Applies -1 offset: `SemanticsId(1)` → `nodes[0]`
    #[inline]
    pub fn get(&self, id: SemanticsId) -> Option<&SemanticsNode> {
        self.nodes.get(id.get() - 1)
    }

    /// Returns a mutable reference to a SemanticsNode.
    ///
    /// The node is conservatively counted as dirty **at the borrow**: the
    /// tree cannot observe what the caller does through `&mut SemanticsNode`
    /// (node-level mutators set the node's own dirty bit, but the tree's
    /// O(1) dirty accounting cannot see that transition), so it presumes
    /// mutation. A borrow that turns out to be read-only costs one spurious
    /// dirty bit that the next flush clears without publishing anything.
    pub fn get_mut(&mut self, id: SemanticsId) -> Option<&mut SemanticsNode> {
        self.unchecked_edges = true;
        self.node_mut_internal(id)
    }

    fn node_mut_internal(&mut self, id: SemanticsId) -> Option<&mut SemanticsNode> {
        let node = self.nodes.get_mut(id.get() - 1)?;
        self.memberships.get_mut().remove(&id);
        if !node.is_dirty() {
            node.mark_dirty();
        }
        self.dirty.insert(id);
        Some(node)
    }

    /// Removes `id` and every descendant in `O(N)`.
    ///
    /// Unlinks `id` from its external parent once (marking that parent dirty),
    /// then evicts every node in the subtree from storage, `root`, `dirty`,
    /// `memberships`, and the stable index before retiring removed descendants
    /// under panic containment. Returns the removed `id` node.
    ///
    /// Returns `None` if `id` is not live, or, with a [`RefusedEdit`] and
    /// nothing removed, if the pre-walk meets a node twice. That is a
    /// corrupted cycle: [`Self::add_child`] rejects every link that would
    /// create one, so only direct node edits through [`Self::get_mut`] can.
    ///
    /// The pre-walk keeps its own stack, so a deep subtree costs no Rust
    /// stack. Use [`Self::remove_shallow`] to remove one node and orphan its
    /// children instead.
    pub fn remove(&mut self, id: SemanticsId) -> Option<SemanticsNode> {
        if !self.contains(id) {
            return None;
        }

        // Pre-walk: every descendant lands after its parent in `worklist`.
        let mut worklist: SmallVec<[SemanticsId; 32]> = SmallVec::new();
        let mut to_visit: SmallVec<[SemanticsId; 32]> = SmallVec::new();
        let mut visited: FxHashSet<SemanticsId> = FxHashSet::default();
        to_visit.push(id);
        while let Some(current) = to_visit.pop() {
            if !visited.insert(current) {
                self.refuse(RefusedEdit::CycleBelow { node: id });
                return None;
            }
            worklist.push(current);
            if let Some(node) = self.get(current) {
                to_visit.extend(node.children().iter().copied());
            }
        }

        // Unlink the removed subtree's root from its external parent once,
        // marking that parent dirty so incremental publishing reports the
        // updated children list. Internal parent-child links inside the
        // removed subtree are discarded directly in O(N) instead of O(N^2)
        // per-child `SmallVec::retain` scans.
        if let Some(parent_id) = self.get(id).and_then(SemanticsNode::parent)
            && !visited.contains(&parent_id)
            && let Some(parent) = self.node_mut_internal(parent_id)
        {
            parent.remove_child(id);
        }

        // Evict every node from tree indices before dropping any descendant
        // so a panicking handler destructor cannot leave the tree half-removed.
        let mut removed_root = None;
        let mut retired_descendants: SmallVec<[SemanticsNode; 16]> = SmallVec::new();
        for node_id in worklist.into_iter().rev() {
            if self.root == Some(node_id) {
                self.root = None;
            }
            let removed = self.nodes.try_remove(node_id.get() - 1);
            self.memberships.get_mut().remove(&node_id);
            self.dirty.remove(&node_id);
            if let Some(stable) = removed.as_ref().and_then(SemanticsNode::accessibility_id) {
                self.forget_stable(stable.as_u64(), node_id);
            }
            if let Some((host, _)) = removed.as_ref().and_then(SemanticsNode::hosted_region) {
                self.forget_hosted_region(host, node_id);
            }
            if node_id == id {
                removed_root = removed;
            } else if let Some(node) = removed {
                retired_descendants.push(node);
            }
        }
        if !retired_descendants.is_empty() {
            let mut first = flui_foundation::panic::FirstPanic::new();
            for node in retired_descendants {
                first.retire(node);
            }
            first.resume();
        }
        removed_root
    }

    /// Removes a single SemanticsNode from the tree **without**
    /// cascading to descendants. Descendants are orphaned in storage
    /// (their `parent` pointers still reference the now-deleted slot —
    /// use only when the caller will re-attach or drop them
    /// immediately).
    ///
    /// **Contract change**: the parent's children vector IS now drained
    /// of `id` before the node is dropped. This method used to
    /// intentionally leave the parent's children vec pointing at a
    /// stale id, expecting the caller to handle parent-cleanup; a
    /// review found zero production callers actually exercising that
    /// escape-hatch, so the cleanup was made automatic instead.
    pub fn remove_shallow(&mut self, id: SemanticsId) -> Option<SemanticsNode> {
        if !self.contains(id) {
            return None;
        }
        // Unlink from parent's children vec to match the trait
        // contract. `node_mut_internal` marks the parent dirty without
        // invalidating `unchecked_edges`, which is load-bearing for
        // incremental publishing: the parent's children list is part of its
        // published payload, and republishing the parent tells an adapter
        // the child is gone.
        if let Some(parent_id) = self.get(id).and_then(SemanticsNode::parent)
            && let Some(parent) = self.node_mut_internal(parent_id)
        {
            parent.remove_child(id);
        }
        if self.root == Some(id) {
            self.root = None;
        }
        let removed = self.nodes.try_remove(id.get() - 1);
        if let Some(removed_node) = removed.as_ref() {
            let orphaned: smallvec::SmallVec<[SemanticsId; 8]> =
                removed_node.children().iter().copied().collect();
            for child_id in orphaned {
                if let Some(child) = self.node_mut_internal(child_id)
                    && child.parent() == Some(id)
                {
                    child.set_parent(None);
                }
            }
        }
        self.memberships.get_mut().remove(&id);
        self.dirty.remove(&id);
        if let Some(stable) = removed.as_ref().and_then(SemanticsNode::accessibility_id) {
            self.forget_stable(stable.as_u64(), id);
        }
        if let Some((host, _)) = removed.as_ref().and_then(SemanticsNode::hosted_region) {
            self.forget_hosted_region(host, id);
        }
        removed
    }

    /// Drops one arena id from the stable index and records the removal for
    /// the publish path's mirror prune.
    fn forget_stable(&mut self, raw: u64, id: SemanticsId) {
        if let Some(entries) = self.stable_index.get_mut(&raw) {
            let before = entries.len();
            entries.retain(|&mut entry| entry != id);
            if before >= 2 && entries.len() < 2 {
                self.aliased_identities -= 1;
            }
            if entries.is_empty() {
                self.stable_index.remove(&raw);
            }
        }
        self.removed_stable.push(raw);
    }

    /// Clears all nodes from the tree.
    ///
    /// Every addressable node's stable identity is recorded as removed (the
    /// same bookkeeping as [`Self::remove_shallow`]), so a publisher
    /// diffing against its last delivered update learns about the wipe.
    pub fn clear(&mut self) {
        self.memberships.get_mut().clear();
        for (_, node) in &self.nodes {
            if let Some(stable) = node.accessibility_id() {
                self.removed_stable.push(stable.as_u64());
            }
        }
        self.nodes.clear();
        self.root = None;
        self.dirty.clear();
        self.stable_index.clear();
        self.hosted_regions.clear();
        self.aliased_identities = 0;
        self.unchecked_edges = false;
        self.refused.clear();
    }

    /// Whether `ancestor` is a strict ancestor of `descendant` (a node is not
    /// its own ancestor).
    ///
    /// Walks `descendant`'s parent chain. The walk stops after `len()` steps,
    /// so a corrupted parent cycle cannot make it loop forever.
    fn is_ancestor_of(&self, ancestor: SemanticsId, descendant: SemanticsId) -> bool {
        std::iter::successors(self.parent(descendant), |&id| self.parent(id))
            .take(self.len())
            .any(|id| id == ancestor)
    }

    // ========== Tree Operations ==========

    /// Takes the edits refused and not yet reported, in order. An assembly runs with the pipeline
    /// borrowed, where a `tracing` subscriber must not be called, so the tree keeps its refusals
    /// until [`SemanticsOwner::take_diagnostics`](crate::SemanticsOwner::take_diagnostics).
    pub(crate) fn take_refused_edits(&mut self) -> Vec<RefusedEdit> {
        std::mem::take(&mut self.refused)
    }

    /// Whether an edit was refused and not yet reported.
    pub(crate) fn has_refused_edits(&self) -> bool {
        !self.refused.is_empty()
    }

    fn refuse(&mut self, edit: RefusedEdit) {
        if self.refused.len() < REFUSED_EDITS_KEPT {
            self.refused.push(edit);
        }
    }

    /// Adds `child_id` as a child of `parent_id`.
    ///
    /// **Auto-detach semantics** — if `child_id` is currently
    /// attached to a different parent, it is removed from that parent's
    /// children vector first. Re-attaching to the same parent is a
    /// short-circuit no-op (`SemanticsNode::add_child` carries the
    /// containment dedup so the children vector never holds a duplicate
    /// id). Mirrors the layer-side guarantee that [`LayerTree::add_child`]
    /// provides.
    ///
    /// Missing-id lookups (either `parent_id` or `child_id` not in the
    /// tree) are silent no-ops.
    ///
    /// [`LayerTree::add_child`]: ../../flui-layer/src/tree/layer_tree.rs
    pub fn add_child(&mut self, parent_id: SemanticsId, child_id: SemanticsId) {
        // Both endpoints must exist — otherwise the call is a no-op.
        if !self.contains(parent_id) || !self.contains(child_id) {
            return;
        }

        // Reject self-attachment outright — `parent_id == child_id` is a
        // 1-cycle, the smallest possible.
        if parent_id == child_id {
            self.refuse(RefusedEdit::CyclicLink {
                parent: parent_id,
                child: child_id,
            });
            return;
        }

        // Reject attaching an ancestor of `parent_id` under it (would
        // create an N-cycle). The cascading `remove` would follow such
        // a cycle to unbounded recursion + stack overflow; this guard
        // makes cycles impossible to enter via the public API.
        if self.is_ancestor_of(child_id, parent_id) {
            self.refuse(RefusedEdit::CyclicLink {
                parent: parent_id,
                child: child_id,
            });
            return;
        }

        // 1. Detach from previous parent if one exists and differs.
        let prev_parent = self.get(child_id).and_then(SemanticsNode::parent);
        if let Some(prev) = prev_parent {
            if prev == parent_id {
                return;
            }
            if let Some(prev_node) = self.node_mut_internal(prev) {
                prev_node.remove_child(child_id);
            }
        }

        // 2. Attach to new parent. When no direct `&mut SemanticsNode` escape
        //    has occurred (`!self.unchecked_edges`), step 1 already proved
        //    `child_id` is absent from `parent.children`, so `push_unique_child`
        //    appends in O(1) without an O(N) duplicate scan.
        let unchecked = self.unchecked_edges;
        if let Some(parent) = self.node_mut_internal(parent_id) {
            if unchecked {
                parent.add_child(child_id);
            } else {
                parent.push_unique_child(child_id);
            }
        }

        // 3. Update child's parent pointer.
        if let Some(child) = self.node_mut_internal(child_id) {
            child.set_parent(Some(parent_id));
        }
    }

    /// Detaches a child from its current parent. A missing parent or child,
    /// or a child belonging to another parent, leaves the tree unchanged.
    pub fn remove_child(&mut self, parent_id: SemanticsId, child_id: SemanticsId) {
        if !self.contains(parent_id) || self.parent(child_id) != Some(parent_id) {
            return;
        }
        // Update parent's children
        if let Some(parent) = self.node_mut_internal(parent_id) {
            parent.remove_child(child_id);
        }

        // Update child's parent
        if let Some(child) = self.node_mut_internal(child_id) {
            child.set_parent(None);
        }
    }

    /// Returns the parent of a node.
    pub fn parent(&self, id: SemanticsId) -> Option<SemanticsId> {
        self.get(id)?.parent()
    }

    /// Returns the children of a node.
    pub fn children(&self, id: SemanticsId) -> Option<&[SemanticsId]> {
        self.get(id).map(SemanticsNode::children)
    }

    /// The addressable nodes the root reaches, parents before children, or
    /// `None` when the rooted shape is not a tree: a node reached twice (a
    /// cycle, or a child under two parents).
    ///
    /// AccessKit assumes a tree and rejects a full update with a node no
    /// parent reaches, and the public node APIs can build either shape,
    /// so the full publish is built from this walk — in O(nodes), the cost it
    /// already pays. An unaddressable node is not published, and its parent
    /// lists none of its children, so its whole subtree is left out.
    pub(crate) fn rooted_nodes(&self) -> Option<Vec<SemanticsId>> {
        let Some(root) = self.root else {
            return Some(Vec::new());
        };
        let mut visited = FxHashSet::default();
        let mut order = Vec::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                return None;
            }
            let Some(node) = self
                .get(id)
                .filter(|node| node.accessibility_id().is_some())
            else {
                continue;
            };
            order.push(id);
            pending.extend(node.children().iter().rev());
        }
        Some(order)
    }

    /// How publication reads `node`, or `None` when the node is unaddressable
    /// (never bound to a render boundary): a node with no stable identity is
    /// not published, the same skip rule as
    /// [`tree_to_update`](crate::tree_to_update).
    ///
    /// The attributes are borrowed in place. `children` — which a node alone
    /// cannot resolve, since it stores its children as arena
    /// [`SemanticsId`]s — holds each addressable child's stable
    /// [`AccessibilityNodeId`] in child order; an unaddressable child is
    /// omitted, so a published node never references one the platform was not
    /// given.
    pub(crate) fn publish_view<'a>(
        &self,
        node: &'a SemanticsNode,
    ) -> Option<crate::accesskit_translation::PublishView<'a>> {
        Some(crate::accesskit_translation::PublishView {
            id: node.accessibility_id()?,
            attrs: node.config().attributes(),
            actions: node.config().effective_actions_as_bits(),
            origin: node.origin(),
            rect: node.rect(),
            clips_children: node.clips_children(),
            told_anew: false,
            children: {
                // AccessKit requires a child list without repeats; its consumer
                // panics on one. Two nodes under one identity repeat a child. The
                // publication refuses a tree whose index shows them
                // (`TreeDefect::SharedIdentity`); a node given its identity
                // through an escaped borrow is not in the index, so the first
                // occurrence is kept.
                let mut children: SmallVec<[crate::AccessibilityNodeId; 4]> = SmallVec::new();
                let may_repeat = self.unchecked_edges || self.has_aliased_identities();
                for id in node
                    .children()
                    .iter()
                    .filter_map(|&child| self.get(child).and_then(SemanticsNode::accessibility_id))
                {
                    if !(may_repeat && children.contains(&id)) {
                        children.push(id);
                    }
                }
                self.append_run_children(node, &mut children);
                children
            },
            text_selection: self.published_document_selection(node),
        })
    }

    /// Appends the text runs `node` lists after its children: the runs of the
    /// text it is, unless regions beneath it hold them, or the runs of the
    /// enclosing text a region holds (ADR-0214 §2 as amended).
    fn append_run_children(
        &self,
        node: &SemanticsNode,
        out: &mut SmallVec<[crate::AccessibilityNodeId; 4]>,
    ) {
        if let Some(runs) = node.config().hosted_runs() {
            let Some(text) = node.parent().and_then(|parent| self.get(parent)) else {
                return;
            };
            if let Some(content) =
                crate::accesskit_translation::published_text(text.config().attributes())
                && self.regions_hold_runs(text, content.run_count())
            {
                out.extend(runs.map_while(|run| content.run_identity(run)));
            }
            return;
        }
        let Some(content) =
            crate::accesskit_translation::published_text(node.config().attributes())
        else {
            return;
        };
        if !self.regions_hold_runs(node, content.run_count()) {
            out.reserve(content.run_count());
            out.extend(content.run_identities().into_iter().flatten());
        }
    }

    /// Whether `text`'s regions in the tree hold all of its `runs` runs, one
    /// consecutive range each. A region the assembly left out (one
    /// clipped away) leaves its runs with no owner, so the text then keeps
    /// every run and its regions list none.
    fn regions_hold_runs(&self, text: &SemanticsNode, runs: usize) -> bool {
        let mut ranges: SmallVec<[std::ops::Range<usize>; 4]> = text
            .children()
            .iter()
            .filter_map(|&child| self.get(child)?.config().hosted_runs())
            .collect();
        ranges.sort_short_by_key(|range| range.start);
        let mut next = 0;
        for range in &ranges {
            if range.start != next {
                return false;
            }
            next = range.end;
        }
        !ranges.is_empty() && next == runs
    }

    /// `node`'s document selection (ADR-0214 §3) as positions in the runs of
    /// the texts its ends name, or `None` when it declares none or either end
    /// names no text beneath it that publishes runs. Each end's byte snaps
    /// down to a character boundary of its text, and a byte past the text's
    /// end to the end, so a selection made against older text never names a
    /// position the runs do not have.
    fn published_document_selection(
        &self,
        node: &SemanticsNode,
    ) -> Option<accesskit::TextSelection> {
        let selection = node.config().document_selection()?;
        let position = |at: &crate::DocumentPosition| {
            let (_, text) = self.text_beneath(node, at.text())?;
            let content = crate::accesskit_translation::published_text(text.config().attributes())?;
            let position = content.position_at_or_before(at.byte())?;
            crate::accesskit_translation::published_position(content, position)
        };
        Some(accesskit::TextSelection {
            anchor: position(selection.anchor())?,
            focus: position(selection.focus())?,
        })
    }

    /// The published node strictly beneath `root` that declares `anchor` and
    /// publishes text runs, walking only addressable nodes as publication
    /// does and never into a document nested beneath `root`, whose texts are
    /// its own (ADR-0214 §4).
    pub(crate) fn text_beneath(
        &self,
        root: &SemanticsNode,
        anchor: &crate::SemanticsAnchor,
    ) -> Option<(SemanticsId, &SemanticsNode)> {
        let mut visited = FxHashSet::default();
        let mut pending: Vec<SemanticsId> = root.children().iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(node) = self
                .get(id)
                .filter(|node| node.accessibility_id().is_some())
            else {
                continue;
            };
            if node.config().anchors().contains(anchor)
                && crate::accesskit_translation::published_text(node.config().attributes())
                    .is_some()
            {
                return Some((id, node));
            }
            if node.config().makes_document_selections() {
                continue;
            }
            pending.extend(node.children().iter().rev().copied());
        }
        None
    }

    /// The texts beneath the document `root`, in the order publication reads
    /// them: each addressable node that publishes text runs and declares an
    /// anchor, never inside a document nested beneath `root` (ADR-0214 §4).
    /// A text nested in another, as one inside a paragraph's inline widget, is
    /// listed after the text that holds it (ADR-0452 §6).
    pub(crate) fn texts_beneath(&self, root: &SemanticsNode) -> Vec<&SemanticsNode> {
        let mut texts = Vec::new();
        let mut visited = FxHashSet::default();
        let mut pending: Vec<SemanticsId> = root.children().iter().rev().copied().collect();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(node) = self
                .get(id)
                .filter(|node| node.accessibility_id().is_some())
            else {
                continue;
            };
            if !node.config().anchors().is_empty()
                && crate::accesskit_translation::published_text(node.config().attributes())
                    .is_some()
            {
                texts.push(node);
            }
            if node.config().makes_document_selections() {
                continue;
            }
            pending.extend(node.children().iter().rev().copied());
        }
        texts
    }

    // ========== Coordinates ==========

    /// Where `id`'s coordinate space lies in the window's logical
    /// coordinates: its origin and its ancestors', added up. Zero for a
    /// missing id.
    #[must_use]
    pub fn window_origin(&self, id: SemanticsId) -> Offset {
        std::iter::successors(self.get(id), |node| self.get(node.parent()?))
            .take(self.len())
            .fold(Offset::ZERO, |sum, node| sum + node.origin())
    }

    /// `id`'s rect in the window's logical coordinates.
    #[must_use]
    pub fn window_rect(&self, id: SemanticsId) -> Option<Rect<f64>> {
        Some(
            self.get(id)?
                .rect()
                .translate_offset(self.window_origin(id)),
        )
    }

    /// `id`'s unclipped rect, which a reveal scrolls to, in the window's
    /// logical coordinates.
    #[must_use]
    pub fn window_reveal_rect(&self, id: SemanticsId) -> Option<Rect<f64>> {
        Some(
            self.get(id)?
                .reveal_rect()
                .translate_offset(self.window_origin(id)),
        )
    }

    /// Where a pointer reaches `id`, in the window's logical coordinates, when
    /// that is less than its rect.
    pub(crate) fn window_hit_rects(&self, id: SemanticsId) -> Option<Vec<Rect<f64>>> {
        let rects = self.get(id)?.hit_rects()?;
        let origin = self.window_origin(id);
        Some(
            rects
                .iter()
                .map(|rect| rect.translate_offset(origin))
                .collect(),
        )
    }

    /// Moves `id`'s coordinate space ([`SemanticsNode::set_origin`]); the
    /// origin it already has changes nothing.
    pub fn set_origin(&mut self, id: SemanticsId, origin: Offset) {
        if self.get(id).is_some_and(|node| node.origin() != origin)
            && let Some(node) = self.node_mut_internal(id)
        {
            node.set_origin(origin);
        }
    }

    /// Says that `rect` is what the clips above `id` leave of it, in its own space
    /// ([`SemanticsNode::set_shown_rect`]); the rect it already has changes nothing.
    pub fn set_shown_rect(&mut self, id: SemanticsId, rect: Rect<f64>) {
        if self.get(id).is_some_and(|node| node.rect() != rect)
            && let Some(node) = self.node_mut_internal(id)
        {
            node.set_shown_rect(rect);
        }
    }

    // ========== Replacing a tree around the subtrees it keeps ==========

    /// Takes out every node the root reaches but `kept` and what lies below them,
    /// and leaves the tree without a root: each kept node stays under its id, with
    /// no parent, for [`Self::insert_over`] to put under a new one. A kept node
    /// below another one stays there. With none kept the tree is left empty.
    ///
    /// The nodes taken out are the caller's to drop, since dropping one runs
    /// its handlers' destructors.
    pub fn take_all_but(&mut self, kept: &[SemanticsId]) -> Vec<SemanticsNode> {
        if kept.is_empty() {
            let taken: Vec<SemanticsNode> = self.nodes.drain().collect();
            self.removed_stable.extend(
                taken
                    .iter()
                    .filter_map(SemanticsNode::accessibility_id)
                    .map(AccessibilityNodeId::as_u64),
            );
            self.clear();
            return taken;
        }
        let root = self.root.take();
        self.take_down_to(kept, |_, pending, unreached| {
            if let Some(root) = root {
                if kept.contains(&root) {
                    unreached.retain(|&mut (id, _)| id != root);
                } else {
                    pending.push(root);
                }
            }
        })
    }

    /// Takes everything below `id` out but `kept` and what lies below them, as
    /// [`Self::take_all_but`] does, for [`Self::replace_over`] to put another
    /// node over them in the place of `id`.
    pub fn take_below(&mut self, id: SemanticsId, kept: &[SemanticsId]) -> Vec<SemanticsNode> {
        self.take_down_to(kept, |tree, pending, unreached| {
            if let Some(node) = tree.get(id) {
                tree.list_children_with_a_parent(node, pending, unreached);
            }
        })
    }

    /// Takes out the nodes `from` names, once the kept ones have lost their
    /// parents, and all below them down to `kept`. Any kept node the walk never
    /// reaches (because it lies below another kept node, or outside what was
    /// taken) gets its surviving parent back in `O(kept)`.
    fn take_down_to(
        &mut self,
        kept: &[SemanticsId],
        from: impl FnOnce(&Self, &mut Vec<SemanticsId>, &mut SmallVec<[(SemanticsId, SemanticsId); 16]>),
    ) -> Vec<SemanticsNode> {
        self.memberships.get_mut().clear();
        let mut unreached: SmallVec<[(SemanticsId, SemanticsId); 16]> = SmallVec::new();
        for &id in kept {
            if let Some(node) = self.nodes.get_mut(id.get() - 1) {
                if let Some(old_parent) = node.parent() {
                    unreached.push((id, old_parent));
                }
                node.set_parent(None);
            }
        }
        let mut taken = Vec::new();
        let mut pending = Vec::new();
        from(self, &mut pending, &mut unreached);
        while let Some(id) = pending.pop() {
            let Some(node) = self.nodes.try_remove(id.get() - 1) else {
                continue;
            };
            self.dirty.remove(&id);
            if let Some(stable) = node.accessibility_id() {
                self.forget_stable(stable.as_u64(), id);
            }
            if let Some((host, _)) = node.hosted_region() {
                self.forget_hosted_region(host, id);
            }
            self.list_children_with_a_parent(&node, &mut pending, &mut unreached);
            taken.push(node);
        }
        for (child, old_parent) in unreached {
            if self
                .get(old_parent)
                .is_some_and(|parent| parent.children().contains(&child))
                && let Some(node) = self.nodes.get_mut(child.get() - 1)
                && node.parent().is_none()
            {
                node.set_parent(Some(old_parent));
            }
        }
        taken
    }

    /// Lists the children of `node` but the kept ones, which alone have lost
    /// their parent, and drops each reached kept child from `unreached`.
    fn list_children_with_a_parent(
        &self,
        node: &SemanticsNode,
        listed: &mut Vec<SemanticsId>,
        unreached: &mut SmallVec<[(SemanticsId, SemanticsId); 16]>,
    ) {
        for &child in node.children() {
            match self.get(child).map(SemanticsNode::parent) {
                Some(Some(_)) => listed.push(child),
                Some(None) => unreached.retain(|&mut (id, _)| id != child),
                None => {}
            }
        }
    }

    /// Inserts `node`, which has no links yet, as the parent of `children`,
    /// in the order given.
    ///
    /// A child is as dirty as it was: nothing it publishes names its parent.
    /// One that is missing or already has a parent is left out, with a
    /// [`RefusedEdit`].
    pub fn insert_over(&mut self, node: SemanticsNode, children: &[SemanticsId]) -> SemanticsId {
        let id = self.insert(node);
        self.put_under(id, children);
        id
    }

    /// Puts `node`, which has no links yet, in the place of `id`: under the
    /// parent `id` has, as the parent of `children`, which [`Self::take_below`]
    /// left or [`Self::insert_over`] added. Returns the node that was there.
    ///
    /// Under another identity than `id` had, the parent is published again too: its list names
    /// the node by it.
    pub fn replace_over(
        &mut self,
        id: SemanticsId,
        mut node: SemanticsNode,
        children: &[SemanticsId],
    ) -> Option<SemanticsNode> {
        let parent = self.get(id)?.parent();
        node.set_parent(parent);
        node.mark_dirty();
        let stable = node.accessibility_id();
        let new_host = node.hosted_region().map(|(host, _)| host);
        let was = std::mem::replace(self.nodes.get_mut(id.get() - 1)?, node);
        self.dirty.insert(id);
        self.memberships.get_mut().remove(&id);
        if was.accessibility_id() != stable {
            if let Some(parent) = parent {
                self.mark_dirty(parent);
            }
            if let Some(was) = was.accessibility_id() {
                self.forget_stable(was.as_u64(), id);
            }
            if let Some(stable) = stable {
                self.index_stable(stable.as_u64(), id);
            }
        }
        let old_host = was.hosted_region().map(|(host, _)| host);
        if old_host != new_host {
            if let Some(host) = old_host {
                self.forget_hosted_region(host, id);
            }
            if let Some(host) = new_host {
                self.index_hosted_region(host, id);
            }
        }
        for &child in was.children() {
            if let Some(child) = self.nodes.get_mut(child.get() - 1)
                && child.parent() == Some(id)
            {
                child.set_parent(None);
            }
        }
        self.put_under(id, children);
        Some(was)
    }

    /// Makes `id` the parent of those of `children` that have none and that it does
    /// not lie below.
    fn put_under(&mut self, id: SemanticsId, children: &[SemanticsId]) {
        // The one node without a parent `id` may lie below.
        let top = std::iter::successors(Some(id), |&id| self.parent(id))
            .take(self.len())
            .last();
        let mut listed = Vec::with_capacity(children.len());
        for &child in children {
            match self.nodes.get_mut(child.get() - 1) {
                Some(node) if node.parent().is_none() && Some(child) != top => {
                    node.set_parent(Some(id));
                    listed.push(child);
                }
                _ => self.refuse(RefusedEdit::ChildLeftOut { parent: id, child }),
            }
        }
        if let Some(node) = self.nodes.get_mut(id.get() - 1) {
            node.set_children(listed);
        }
    }

    // ========== Dirty Tracking ==========

    /// Returns all dirty node ids in the tree.
    pub fn dirty_nodes(&self) -> impl Iterator<Item = SemanticsId> + '_ {
        self.nodes
            .iter()
            .filter(|(_, node)| node.is_dirty())
            .map(|(index, _)| SemanticsId::new(index + 1))
    }

    /// Marks a single node as dirty (no-op for a missing id).
    ///
    /// The tree-level entry point for "this node's published payload is
    /// stale": routes through `node_mut_internal` so the O(1) dirty
    /// accounting observes the transition without invalidating edge tracking.
    pub fn mark_dirty(&mut self, id: SemanticsId) {
        let _ = self.node_mut_internal(id);
    }

    /// Marks every node as dirty.
    ///
    /// The full-republish primitive (`SemanticsOwner::send_full_tree`):
    /// after this, a flush re-examines every node.
    pub fn mark_all_dirty(&mut self) {
        for (index, node) in &mut self.nodes {
            node.mark_dirty();
            self.dirty.insert(SemanticsId::new(index + 1));
        }
    }

    /// Marks all nodes as clean.
    ///
    /// The dirty set keeps its room while it is at most 256 ids
    /// (`KEPT_DIRTY_ROOM`), so a frame that changes a few nodes marks them
    /// without asking the heap for a new set; a set grown past that, by a full
    /// republish, is let go rather than pinned for the tree's life.
    pub fn mark_all_clean(&mut self) {
        // Bits are cleared through the set, not a full-arena sweep: only
        // members can have a set bit (every bit-setting seam also inserts),
        // so this is O(dirty).
        for id in self.dirty.drain() {
            if let Some(node) = self.nodes.get_mut(id.get() - 1) {
                node.mark_clean();
            }
        }
        if self.dirty.capacity() > KEPT_DIRTY_ROOM {
            self.dirty = FxHashSet::default();
        }
    }

    /// Returns true if any node may be dirty — O(1).
    ///
    /// Backed by the maintained dirty set rather than a scan; see the
    /// `dirty` field doc for why the scan was the wrong shape (it walked
    /// the entire arena precisely on the idle frame) and for the
    /// conservative-superset contract (`true` can be spurious after a
    /// read-only `&mut` borrow; `false` is always exact).
    pub fn has_dirty_nodes(&self) -> bool {
        !self.dirty.is_empty()
    }

    /// The maintained dirty-id set — O(dirty) to iterate, unordered.
    ///
    /// A superset of the truly-dirty nodes (see the `dirty` field doc):
    /// consumers re-check [`SemanticsNode::is_dirty`] per member and skip
    /// ids that died since marking.
    pub fn dirty_ids(&self) -> impl Iterator<Item = SemanticsId> + '_ {
        self.dirty.iter().copied()
    }

    // ========== Stable-Identity Lookup ==========

    /// Resolves a stable [`AccessibilityNodeId`] to its arena id — `None`
    /// when the identity is not in the arena **or is ambiguous** (aliased
    /// by more than one node, possible only in hand-built trees; callers
    /// treat ambiguity as "cannot address" exactly like
    /// [`SemanticsOwner::resolve_action`](crate::SemanticsOwner)).
    pub fn find_by_accessibility_id(&self, id: AccessibilityNodeId) -> Option<SemanticsId> {
        match self.stable_index.get(&id.as_u64())?.as_slice() {
            &[single] => Some(single),
            _ => None,
        }
    }

    /// Every live arena node that publishes under `id`, in insertion order:
    /// empty when none does, more than one when the identity is aliased.
    pub(crate) fn nodes_with_accessibility_id(&self, id: AccessibilityNodeId) -> &[SemanticsId] {
        self.stable_index
            .get(&id.as_u64())
            .map_or(&[], SmallVec::as_slice)
    }

    /// Whether any live arena node publishes under this raw stable id.
    pub(crate) fn is_accessibility_id_live(&self, raw: u64) -> bool {
        self.stable_index.contains_key(&raw)
    }

    /// Views the pending removed stable accessibility IDs without draining them.
    pub(crate) fn removed_accessibility_ids(&self) -> &[u64] {
        &self.removed_stable
    }

    /// Drains the stable identities removed since the last drain.
    ///
    /// The publish path's O(removed) prune feed — see the `removed_stable`
    /// field doc. May contain duplicates and identities that have since
    /// been re-inserted; consumers re-check liveness per entry.
    pub(crate) fn take_removed_accessibility_ids(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.removed_stable)
    }

    /// Replaces the node stored at `id` in place with `node`, preserving `id`'s
    /// arena slot and parent link (so the parent's children list stays valid
    /// without re-linking).
    ///
    /// Children removed from the previous node have their `parent` cleared when
    /// it still pointed to `id`; newly listed children with no current parent
    /// have `parent` set to `Some(id)` (without stealing children owned by
    /// another parent or creating self-parent links). Returns `false` (and
    /// changes nothing) if `id` is not live.
    pub fn replace_node(&mut self, id: SemanticsId, mut node: SemanticsNode) -> bool {
        let new_has_children = !node.children().is_empty();
        let Some(slot) = self.nodes.get_mut(id.get() - 1) else {
            return false;
        };
        if new_has_children || !slot.children().is_empty() {
            self.unchecked_edges = true;
        }
        node.set_parent(slot.parent());
        self.memberships.get_mut().remove(&id);
        let new_children: smallvec::SmallVec<[SemanticsId; 8]> =
            node.children().iter().copied().collect();
        let old = std::mem::replace(slot, node);

        for &child_id in old.children() {
            if child_id != id
                && !new_children.contains(&child_id)
                && let Some(child) = self.nodes.get_mut(child_id.get() - 1)
                && child.parent() == Some(id)
            {
                child.set_parent(None);
            }
        }
        for &child_id in &new_children {
            if child_id != id
                && let Some(child) = self.nodes.get_mut(child_id.get() - 1)
                && child.parent().is_none()
            {
                child.set_parent(Some(id));
            }
        }

        let old_stable = old.accessibility_id();
        let new_stable = self.nodes[id.get() - 1].accessibility_id();
        if old_stable != new_stable {
            if let Some(stable) = old_stable {
                self.forget_stable(stable.as_u64(), id);
            }
            if let Some(stable) = new_stable {
                self.index_stable(stable.as_u64(), id);
            }
        }
        let old_host = old.hosted_region().map(|(host, _)| host);
        let new_host = self.nodes[id.get() - 1]
            .hosted_region()
            .map(|(host, _)| host);
        if old_host != new_host {
            if let Some(host) = old_host {
                self.forget_hosted_region(host, id);
            }
            if let Some(host) = new_host {
                self.index_hosted_region(host, id);
            }
        }

        // Replacement is a mutation: the slot's published payload changed.
        self.mark_dirty(id);
        true
    }

    /// Whether an escaped mutable borrow or replacement may have edited edges
    /// outside `add_child`/`remove_child`.
    pub(crate) const fn has_unchecked_edges(&self) -> bool {
        self.unchecked_edges
    }

    // ========== Iteration ==========

    /// Returns an iterator over all (SemanticsId, &SemanticsNode) pairs.
    pub fn iter(&self) -> impl Iterator<Item = (SemanticsId, &SemanticsNode)> + '_ {
        self.nodes
            .iter()
            .map(|(index, node)| (SemanticsId::new(index + 1), node))
    }

    /// Returns a mutable iterator over all (SemanticsId, &mut SemanticsNode)
    /// pairs.
    ///
    /// Every yielded node is conservatively counted as dirty, for the same
    /// reason [`Self::get_mut`] counts its borrow: the tree cannot observe
    /// mutation through the handed-out `&mut`, and under-counting would let
    /// a real change slip past the O(1) dirty check.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (SemanticsId, &mut SemanticsNode)> + '_ {
        self.unchecked_edges = true;
        self.mark_all_dirty();
        self.memberships.get_mut().clear();
        self.nodes
            .iter_mut()
            .map(|(index, node)| (SemanticsId::new(index + 1), node))
    }

    /// A token that stays alive while `id` is neither mutated, replaced nor
    /// removed and the root does not change: a detached snapshot holds its
    /// `Weak` and checks it before acting. The token is minted on first
    /// request; a change drops it, so a tree nobody snapshots allocates none.
    pub(crate) fn membership(&self, id: SemanticsId) -> Option<Weak<()>> {
        if !self.nodes.contains(id.get() - 1) {
            return None;
        }
        let mut memberships = self.memberships.borrow_mut();
        Some(Rc::downgrade(
            memberships.entry(id).or_insert_with(|| Rc::new(())),
        ))
    }
}

impl Default for SemanticsTree {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// SLAB-TREE HYGIENE TESTS (add_child auto-detach + remove cascade)
// ============================================================================

#[cfg(test)]
mod slab_hygiene_tests {
    use crate::node::SemanticsNode;
    use crate::tree::SemanticsTree;
    use flui_foundation::SemanticsId;

    fn empty_node() -> SemanticsNode {
        SemanticsNode::new()
    }

    #[test]
    fn cycle_rejection_and_remove_cascade() {
        let mut tree = SemanticsTree::new();
        let root = tree.insert(empty_node());
        let mid = tree.insert(empty_node());
        let leaf = tree.insert(empty_node());
        tree.add_child(root, mid);
        tree.add_child(mid, leaf);
        assert_eq!(tree.len(), 3);

        // Would create a 3-cycle: root -> mid -> leaf -> root. Pre-rejection,
        // `tree.remove(root)` recursed indefinitely.
        tree.add_child(leaf, root);

        // Tree shape unchanged after the rejected call.
        assert_eq!(tree.get(root).unwrap().parent(), None);
        let empty: &[SemanticsId] = &[];
        assert_eq!(tree.get(leaf).unwrap().children(), empty);

        // Removal cascades to every descendant and terminates.
        assert!(tree.remove(root).is_some());
        assert_eq!(tree.len(), 0);
        assert!(!tree.contains(mid));
        assert!(!tree.contains(leaf));
    }

    #[test]
    fn unchecked_edges_fast_path_survives_incremental_edits_and_falls_back_on_escaped_borrow() {
        let mut tree = SemanticsTree::new();
        let root = tree.insert(empty_node());
        let a = tree.insert(empty_node());
        let b = tree.insert(empty_node());
        tree.add_child(root, a);
        tree.add_child(root, b);
        tree.mark_dirty(a);
        assert!(
            !tree.unchecked_edges,
            "tree-managed insert, add_child and mark_dirty must keep unchecked_edges false"
        );
        assert!(tree.remove(b).is_some());
        assert!(
            !tree.unchecked_edges,
            "tree-managed remove/remove_shallow must keep unchecked_edges false"
        );

        // Replacing a parent that currently holds children invalidates the inverse-edge fast path
        // so re-attaching `a` cannot violate `push_unique_child`.
        assert!(tree.replace_node(root, empty_node()));
        assert!(
            tree.unchecked_edges,
            "replace_node over a parent with children must latch unchecked_edges"
        );

        tree.clear();
        assert!(!tree.unchecked_edges, "clear resets unchecked_edges");
        let root2 = tree.insert(empty_node());
        let c = tree.insert(empty_node());
        // Direct `&mut SemanticsNode` mutation via `get_mut` latches `unchecked_edges` and makes
        // subsequent `add_child` deduplicate pre-pushed child IDs safely.
        tree.get_mut(root2).unwrap().add_child(c);
        assert!(tree.unchecked_edges);
        tree.add_child(root2, c);
        assert_eq!(tree.get(root2).unwrap().children(), &[c]);
    }

    #[test]
    fn remove_non_root_subtree_unlinks_parent_once_and_cleans_descendants() {
        let mut tree = SemanticsTree::new();
        let root = tree.insert(empty_node());
        let sub_root = tree.insert(empty_node());
        let child = tree.insert(empty_node());
        let grandchild = tree.insert(empty_node());
        tree.set_root(Some(root));
        tree.add_child(root, sub_root);
        tree.add_child(sub_root, child);
        tree.add_child(child, grandchild);
        tree.nodes[root.get() - 1].mark_clean();
        tree.dirty.clear();

        assert!(tree.remove(sub_root).is_some());
        assert!(!tree.unchecked_edges);
        assert_eq!(tree.get(root).unwrap().children(), []);
        assert!(tree.get(root).unwrap().is_dirty());
        assert!(!tree.contains(sub_root));
        assert!(!tree.contains(child));
        assert!(!tree.contains(grandchild));
        assert_eq!(tree.len(), 1);
    }

    #[test]
    fn replace_node_updates_child_parent_links_without_dirtying_retained_children() {
        let mut tree = SemanticsTree::new();
        let root = tree.insert(empty_node());
        let kept = tree.insert(empty_node());
        let dropped = tree.insert(empty_node());
        let adopted = tree.insert(empty_node());
        tree.set_root(Some(root));
        tree.add_child(root, kept);
        tree.add_child(root, dropped);
        tree.mark_all_clean();

        let mut replacement = empty_node();
        replacement.add_child(kept);
        replacement.add_child(adopted);
        assert!(tree.replace_node(root, replacement));
        assert_eq!(tree.get(dropped).unwrap().parent(), None);
        assert_eq!(tree.get(kept).unwrap().parent(), Some(root));
        assert!(!tree.get(kept).unwrap().is_dirty());
        assert_eq!(tree.get(adopted).unwrap().parent(), Some(root));
    }

    #[test]
    fn hosted_regions_index_tracks_insert_replace_remove_and_clear() {
        let host_a = flui_foundation::RenderId::new(11);
        let host_b = flui_foundation::RenderId::new(22);
        let mut ids = crate::SemanticsIdentitySource::default()
            .allocate(2)
            .unwrap();
        let region_two = ids.pop().unwrap();
        let region_one = ids.pop().unwrap();

        let mut tree = SemanticsTree::new();
        let root = tree.insert(empty_node());
        let first = tree.insert(SemanticsNode::new().with_region(region_one, host_a, None));
        let second = tree.insert(SemanticsNode::new().with_region(region_two, host_a, None));
        tree.add_child(root, first);
        tree.add_child(root, second);

        assert_eq!(tree.hosted_regions_of(host_a), &[first, second]);
        assert_eq!(tree.hosted_regions_of(host_b), []);

        // Moving `first` onto `host_b` via `replace_node` updates both reverse-index buckets.
        assert!(tree.replace_node(
            first,
            SemanticsNode::new().with_region(region_one, host_b, None),
        ));
        assert_eq!(tree.hosted_regions_of(host_a), &[second]);
        assert_eq!(tree.hosted_regions_of(host_b), &[first]);

        // Removing `second` drops the now-empty `host_a` bucket completely.
        assert!(tree.remove_shallow(second).is_some());
        assert_eq!(tree.hosted_regions_of(host_a), []);
        assert_eq!(tree.hosted_regions_of(host_b), &[first]);

        // Cascading `remove(root)` clears `first` from `host_b` as well.
        assert!(tree.remove(root).is_some());
        assert_eq!(tree.hosted_regions_of(host_b), []);
    }

    #[test]
    fn take_below_and_replace_over_keep_hosted_regions_and_surviving_parents_in_sync() {
        let host_a = flui_foundation::RenderId::new(31);
        let host_b = flui_foundation::RenderId::new(42);
        let mut ids = crate::SemanticsIdentitySource::default()
            .allocate(3)
            .unwrap();
        let region_three = ids.pop().unwrap();
        let region_two = ids.pop().unwrap();
        let region_one = ids.pop().unwrap();

        let mut tree = SemanticsTree::new();
        let region_removed =
            tree.insert(SemanticsNode::new().with_region(region_one, host_a, None));
        let grandchild_kept =
            tree.insert(SemanticsNode::new().with_region(region_two, host_a, None));
        let child_kept = tree.insert_over(empty_node(), &[grandchild_kept]);
        let container = tree.insert_over(empty_node(), &[region_removed, child_kept]);
        let sibling_outside = tree.insert(empty_node());
        let root = tree.insert_over(empty_node(), &[container, sibling_outside]);
        tree.set_root(Some(root));

        assert_eq!(
            tree.hosted_regions_of(host_a),
            &[region_removed, grandchild_kept]
        );

        // `take_below` removes `region_removed`, leaves `child_kept` detached (`parent == None`)
        // so `insert_over` can wrap it, and restores `grandchild_kept` (`parent == Some(child_kept)`)
        // and `sibling_outside` (`parent == Some(root)`).
        let taken = tree.take_below(container, &[child_kept, grandchild_kept, sibling_outside]);
        assert_eq!(taken.len(), 1);
        assert_eq!(tree.hosted_regions_of(host_a), &[grandchild_kept]);
        assert_eq!(tree.parent(child_kept), None);
        assert_eq!(tree.parent(grandchild_kept), Some(child_kept));
        assert_eq!(tree.parent(sibling_outside), Some(root));

        let wrapper = tree.insert_over(empty_node(), &[child_kept]);
        assert_eq!(tree.parent(child_kept), Some(wrapper));
        assert!(
            tree.replace_over(container, empty_node(), &[wrapper])
                .is_some()
        );

        // `replace_over` migrating `grandchild_kept` from `host_a` to `host_b` updates both buckets.
        assert!(
            tree.replace_over(
                grandchild_kept,
                SemanticsNode::new().with_region(region_three, host_b, None),
                &[],
            )
            .is_some()
        );
        assert_eq!(tree.hosted_regions_of(host_a), []);
        assert_eq!(tree.hosted_regions_of(host_b), &[grandchild_kept]);
        assert!(!tree.has_refused_edits());
    }
}
