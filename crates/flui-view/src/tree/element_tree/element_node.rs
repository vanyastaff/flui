//! [`ElementNode`]: one element and its tree metadata.

use std::any::TypeId;

use flui_foundation::{ElementId, ViewKey};
use smallvec::SmallVec;

use crate::element::ElementKind;
use crate::view::ElementBase;

use super::InheritedScope;
use super::last_build::LastBuild;

/// A node in the Element tree.
///
/// Contains the Element plus metadata for tree traversal.
pub struct ElementNode {
    /// The actual Element.
    ///
    /// Normally `Some`. A `None` hole exists ONLY transiently inside
    /// [`BuildOwner::build_scope`](crate::owner::BuildOwner), between
    /// [`ElementTree::take_element`](super::ElementTree::take_element) and [`ElementTree::put_element`](super::ElementTree::put_element), while
    /// the element runs its own `build()` against a live read view of the
    /// rest of the tree. By-value extraction is what lets the element be
    /// `&mut`-borrowed AND hand the slab a `&` borrow at the same time
    /// without aliasing. Outside that window every accessor assumes `Some`;
    /// during it, ancestor walks read [`Self::element_opt`] (which returns
    /// `None` for the hole rather than panicking).
    pub(crate) kind: Option<ElementKind>,
    /// Parent Element ID (None for root).
    pub(crate) parent: Option<ElementId>,
    /// Depth in the tree (root = 0). Private so every write goes through
    /// [`Self::set_depth`], which also stamps the element.
    ///
    /// Narrower than the `usize` it is read as, so that `child_slots` fits
    /// beside it.
    depth: u32,
    /// How many children the last build declared, which is more than
    /// [`Self::child_ids`] lists once one of them was released
    /// ([`Self::release_child`]). Read only while the list holds a child: an
    /// element without one has every child mounted by its next build.
    child_slots: u32,
    /// Slot index within the parent's children. Read through [`Self::slot`].
    slot: u32,
    /// The build pass this element last built in.
    pub(crate) last_build: LastBuild,
    /// The `GlobalKey` registered for this element, if any.
    ///
    /// Set at mount time by `ElementTree::insert` /
    /// `::mount_root_with_pipeline_owner` when the view's
    /// `View::key()` returns a key whose `ViewKey::is_global_key()` is
    /// `true`. Read at end-of-frame `BuildOwner::finalize_tree` to
    /// unregister the entry from `BuildOwner::global_keys`.
    ///
    /// Stored by value rather than as a hash: the registry it unregisters
    /// from resolves by key *identity* (`ViewKey::key_eq`), using the hash
    /// only to pick a bucket, so a hash alone could unregister the wrong
    /// entry whenever two distinct keys collide.
    ///
    /// Kept as a side channel on the node because the `View` value is owned by
    /// `ElementCore` and not available at the dispatch boundary used for
    /// finalization.
    ///
    /// Boxed twice: few elements have one, and the pointer to a trait object is two words in every
    /// node.
    pub(crate) registered_global_key: Option<Box<Box<dyn ViewKey>>>,
    /// This node's slab-id-based child list — the single, authoritative
    /// element child graph.
    ///
    /// Filled a child at a time by the first build of this element
    /// ([`ElementTree::mount_next_child`](super::ElementTree::mount_next_child)) and
    /// written whole by every later one
    /// ([`reconcile_children_by_id`](super::super::id_reconcile::reconcile_children_by_id));
    /// read by every child traversal in the framework (build, mount, unmount,
    /// dirty-collection).
    ///
    /// In the order of the views the last build returned. Entry `i` stands at
    /// slot `i` until a child leaves for another parent
    /// ([`Self::release_child`]); the children after it keep their slots, so a
    /// child is found by its slot through
    /// [`ElementTree::child_index`](super::ElementTree::child_index).
    ///
    /// Two ids sit inline, in the bytes a `Vec` header takes, so a leaf, a
    /// single-child wrapper and a pair allocate no list.
    child_ids: SmallVec<[ElementId; 2]>,
    /// The set of [`InheritedView`](crate::view::InheritedView) providers in
    /// scope at this node — `provider view TypeId → provider ElementId` — so
    /// `BuildContext::depend_on_inherited` / `get_inherited` resolve the
    /// nearest `P` provider in **O(1)** instead of an O(depth) ancestor walk.
    /// (Only those two inherited lookups read this map; the `find_ancestor_*`
    /// family still walks, as it matches arbitrary — not just inherited —
    /// ancestor types.)
    ///
    /// Built top-down at [`insert`](super::ElementTree::insert) /
    /// [`mount_root_with_pipeline_owner`](super::ElementTree::mount_root_with_pipeline_owner):
    /// a non-provider aliases its parent's map by refcount (`Arc::clone`); a
    /// provider stores
    /// `parent_map + (view_type_id → self)` so nested same-type providers
    /// shadow nearest-wins. Recomputed for a re-taken subtree on GlobalKey
    /// reparent. Like `parent`/`depth`/`child_ids` it is a node field, so it
    /// survives the `build_scope` take/put window and a building element can
    /// read its own scope while its `element` slot is a hole.
    ///
    /// The map is keyed on the published `TypeId` and is a plain
    /// `Arc<FxHashMap>` with copy-on-insert-at-providers rather than a persistent
    /// HAMT — provider counts in a UI scope are tiny, so the per-provider
    /// O(k) clone is effectively O(1) and avoids a new dependency. A node
    /// outside every provider holds no map ([`InheritedScope::EMPTY`]).
    pub(crate) inherited: InheritedScope,
}

fn narrow_slot(slot: usize) -> u32 {
    u32::try_from(slot).expect("BUG: an element has fewer than 2^32 children")
}

impl ElementNode {
    /// Create a new ElementNode.
    pub fn new(kind: ElementKind, parent: Option<ElementId>, slot: usize) -> Self {
        let mut node = Self {
            kind: Some(kind),
            parent,
            depth: 0,
            child_slots: 0,
            slot: narrow_slot(slot),
            last_build: LastBuild::default(),
            registered_global_key: None,
            child_ids: SmallVec::new(),
            // Empty until the tree sets the real scope against the parent's
            // map (insert / mount_root_*), mirroring how `depth` is
            // finalised by the caller right after construction.
            inherited: InheritedScope::EMPTY,
        };
        // Provisional; the tree stamps the real depth before mount.
        node.set_depth(usize::from(parent.is_some()));
        node
    }

    /// Set this node's depth in the tree and stamp it onto its element, so
    /// [`ElementBase::depth`] and [`Self::depth`] never disagree.
    ///
    /// The only writer of the depth. A node is only `&`-borrowed while its
    /// element is extracted for a build, so a write never meets that hole.
    pub(crate) fn set_depth(&mut self, depth: usize) {
        self.depth = u32::try_from(depth).expect("BUG: a tree is shallower than 2^32 levels");
        debug_assert!(
            self.kind.is_some(),
            "BUG: ElementNode::set_depth during the build_scope take/put window"
        );
        if let Some(kind) = self.kind.as_mut() {
            kind.set_depth(crate::view::ElementDepth::new(depth));
        }
    }

    /// The nearest in-scope [`InheritedView`](crate::view::InheritedView)
    /// provider whose view type is `type_id`, in O(1).
    ///
    /// This is the resolved scope at THIS node: for a non-provider it is the
    /// parent's set; for a provider it also includes itself. Build-time
    /// `depend_on` / `find_ancestor` read it via the node (which outlives the
    /// `build_scope` element hole).
    pub(crate) fn inherited_provider(&self, type_id: TypeId) -> Option<ElementId> {
        self.inherited.get(type_id)
    }

    /// Message for the `expect` in the element accessors — the element is
    /// absent only inside the `build_scope` take/put window.
    const ELEMENT_PRESENT: &'static str =
        "ElementNode::element accessed while extracted by build_scope (take/put window)";

    /// Get the Element.
    ///
    /// # Panics
    ///
    /// Panics if the element is currently extracted — the transient hole
    /// `build_scope` opens between `take_element` and `put_element` while it
    /// builds the node by value. Any lookup that can run *during* a build
    /// (every `LiveBuildContext` ancestor walk) must go through [`Self::element_opt`]
    /// instead, so reaching the in-flight node is a clean miss, not a panic.
    pub fn element(&self) -> &dyn ElementBase {
        self.kind.as_ref().expect(Self::ELEMENT_PRESENT).element()
    }

    /// Get the Element mutably.
    ///
    /// # Panics
    ///
    /// Panics on the same extracted-element hole as [`Self::element`] — see
    /// its `# Panics` note.
    pub(crate) fn element_mut(&mut self) -> &mut dyn ElementBase {
        self.kind
            .as_mut()
            .expect(Self::ELEMENT_PRESENT)
            .element_mut()
    }

    /// Get the Element, or `None` if it is currently extracted (the
    /// transient `build_scope` hole — see [`Self::element`]).
    ///
    /// Build-time ancestor walks use this instead of [`Self::element`] so a
    /// lookup that reaches the in-flight node returns a clean miss in every
    /// build profile rather than panicking.
    pub fn element_opt(&self) -> Option<&dyn ElementBase> {
        self.kind.as_ref().map(ElementKind::element)
    }

    /// Get the parent ElementId.
    pub fn parent(&self) -> Option<ElementId> {
        self.parent
    }

    /// Get the depth in the tree.
    pub fn depth(&self) -> usize {
        self.depth as usize
    }

    /// Get the slot index.
    pub fn slot(&self) -> usize {
        self.slot as usize
    }

    /// Moves this node to another slot of its parent.
    pub(crate) fn set_slot(&mut self, slot: usize) {
        self.slot = narrow_slot(slot);
    }

    /// The key of the view this element holds, or `None` for a keyless view
    /// or a node whose element `build_scope` has taken out to build it.
    ///
    /// Borrowed from the element's own view (`ElementBase::current_key`),
    /// the one place the key lives: an update that changes the view changes
    /// what this returns, with nothing to copy or keep in step.
    pub fn key(&self) -> Option<&dyn ViewKey> {
        self.element_opt()?.current_key()
    }

    /// The hash of [`Self::key`], or `None` for a keyless view.
    pub fn key_hash(&self) -> Option<u64> {
        self.key().map(ViewKey::key_hash)
    }

    /// The `GlobalKey` registered for this element (if any).
    pub fn registered_global_key(&self) -> Option<&dyn ViewKey> {
        self.registered_global_key.as_deref().map(|key| &**key)
    }

    /// Hash of the `GlobalKey` registered for this element (if any).
    ///
    /// A derived convenience over [`Self::registered_global_key`] for
    /// tracing and tests. Never an identity: the registry that owns the
    /// registration resolves by `ViewKey::key_eq`.
    pub fn registered_global_key_hash(&self) -> Option<u64> {
        self.registered_global_key.as_ref().map(|k| k.key_hash())
    }

    /// Borrow this node's parallel, id-based child list.
    ///
    /// The slice is in slot order. Entry `i` stands at slot `i` unless a
    /// `GlobalKey` took a child before it to another parent, which leaves the
    /// slots of the others as they were until this element is built again.
    ///
    /// Public because it is the only way to observe a parent's own view of
    /// its children — [`Self::parent`] answers the child's side, and the two
    /// disagreeing is exactly the dangling edge the duplicate-`GlobalKey`
    /// repair exists to clear. Read-only: the write side stays crate-internal
    /// to the reconciler.
    pub fn child_ids(&self) -> &[ElementId] {
        &self.child_ids
    }

    /// Replace this node's parallel, id-based child list.
    ///
    /// Called by [`reconcile_children_by_id`](super::super::id_reconcile::reconcile_children_by_id)
    /// at the end of a reconcile pass with the freshly computed child
    /// order (one id per new view, in new-view order). Overwrites any
    /// previous list wholesale — the caller is responsible for having
    /// already inserted / removed the corresponding slab nodes so the
    /// stored ids all resolve.
    ///
    /// The list keeps its buffer, so a rebuild that keeps the child count
    /// allocates nothing. A list that outgrows its buffer, or shrank to
    /// under a quarter of it, gets a buffer of exactly its own size: growing
    /// in place would round a one-child list up to four slots.
    pub(crate) fn set_child_ids(&mut self, ids: &[ElementId]) {
        let capacity = self.child_ids.capacity();
        if capacity < ids.len() || capacity / 4 > ids.len() {
            self.child_ids = SmallVec::from_slice(ids);
        } else {
            self.child_ids.clear();
            self.child_ids.extend_from_slice(ids);
        }
        self.set_child_slots(ids.len());
    }

    /// Store `ids`, standing in slot order among `slots` slots some of which
    /// are empty.
    pub(in crate::tree) fn set_child_ids_among(&mut self, ids: &[ElementId], slots: usize) {
        self.set_child_ids(ids);
        self.set_child_slots(slots);
    }

    fn set_child_slots(&mut self, slots: usize) {
        self.child_slots =
            u32::try_from(slots).expect("BUG: an element declares fewer than 2^32 children");
    }

    /// How many slots the children of a node that has any stand in: the number
    /// of views its last build declared, the slots of released children
    /// included.
    pub(crate) fn child_slots(&self) -> usize {
        self.child_slots as usize
    }

    /// Make room for exactly `count` children of a node that has none yet:
    /// growing the list a push at a time would round it up.
    pub(super) fn reserve_children(&mut self, count: usize) {
        self.child_ids.reserve_exact(count);
    }

    /// Append `child`, which stands at `slot`, after every child listed.
    pub(super) fn push_child(&mut self, child: ElementId, slot: usize) {
        debug_assert!(
            slot >= self.child_ids.len(),
            "BUG: a child is appended after the ones before its slot"
        );
        self.child_ids.push(child);
        self.set_child_slots(slot + 1);
    }

    /// Take `child` out of the list and leave its slot empty: a `GlobalKey`
    /// took the child away, or it failed and nothing could take its place. The
    /// children after it stand where the last build put them, and the next one
    /// matches its views against those slots. Returns whether the child was
    /// listed.
    pub(crate) fn release_child(&mut self, child: ElementId) -> bool {
        let index = self.child_ids.iter().position(|&listed| listed == child);
        if let Some(index) = index {
            self.child_ids.remove(index);
        }
        index.is_some()
    }

    pub(super) fn commit_child_replacement(
        &mut self,
        index: usize,
        expected_old: ElementId,
        replacement: ElementId,
    ) {
        assert!(
            self.child_ids.get(index) == Some(&expected_old),
            "BUG: a replacement slot must still contain its preflighted old child after mount",
        );
        self.child_ids[index] = replacement;
    }
}

impl std::fmt::Debug for ElementNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElementNode")
            .field("parent", &self.parent)
            .field("depth", &self.depth)
            .field("slot", &self.slot)
            .field(
                "lifecycle",
                &self.kind.as_ref().map(|k| k.element().lifecycle()),
            )
            .finish_non_exhaustive()
    }
}
