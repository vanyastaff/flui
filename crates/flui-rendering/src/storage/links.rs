//! NodeLinks - Tree structure data shared across all protocols.
//!
//! This module provides `NodeLinks`, which stores the parent/child
//! relationships and depth information for render nodes. This is separated from
//! protocol-specific data to allow shared implementation across Box and Sliver
//! protocols.

use flui_foundation::RenderId;
use smallvec::SmallVec;

/// A node's child ids. Two fit inline in the 24 bytes a `Vec` takes, so the
/// leaves and the single- and two-child nodes most of a tree is made of hold
/// their children without a heap block.
pub(crate) type ChildIds = SmallVec<[RenderId; 2]>;

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<ChildIds>() == size_of::<Vec<RenderId>>());

/// Tree structure links shared across all protocols.
///
/// Contains the parent/child relationships and depth information that
/// is common to all render nodes regardless of their protocol.
///
/// # Example
///
/// ```
/// use flui_rendering::storage::NodeLinks;
///
/// let links = NodeLinks::with_depth(2);
/// assert!(links.is_leaf());
/// assert_eq!(links.depth(), 2);
/// ```
#[derive(Debug, Clone)]
pub struct NodeLinks {
    /// Child node IDs in insertion order.
    children: ChildIds,

    /// Depth in the tree (root = 0).
    depth: u16,

    /// How often the child list was edited, so that what is kept by child slot is told from a
    /// list of as many other children. It wraps: a reader compares it with the one of the last
    /// paint, which is not 2³² edits away.
    child_edits: u32,

    /// The layout-mark walk epoch in which a walk last passed this node on
    /// its way to a queued relayout boundary; 0 when none has. Derived from
    /// ancestry like `depth`, so the edge primitives reset both together.
    layout_walk: u64,
}

impl Default for NodeLinks {
    fn default() -> Self {
        Self::new()
    }
}

impl NodeLinks {
    /// Creates new links at depth 0 (root node).
    #[inline]
    #[must_use]
    pub fn new() -> Self {
        Self::with_depth(0)
    }

    /// Creates new links at `depth`.
    #[inline]
    #[must_use]
    pub fn with_depth(depth: u16) -> Self {
        Self {
            children: ChildIds::new(),
            depth,
            child_edits: 0,
            layout_walk: 0,
        }
    }

    // ========================================================================
    // Children Access
    // ========================================================================

    /// Returns the children IDs.
    #[inline]
    #[must_use]
    pub fn children(&self) -> &[RenderId] {
        &self.children
    }

    /// Returns the number of children.
    #[inline]
    #[must_use]
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// Returns true if this node has no children.
    #[inline]
    #[must_use]
    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }

    /// How often the child list was edited: equal to an earlier answer of the same node only while
    /// each slot holds the child it held then.
    #[inline]
    pub(crate) fn child_edits(&self) -> u32 {
        self.child_edits
    }

    /// Adds a child ID to the end.
    #[inline]
    pub(crate) fn add_child(&mut self, child: RenderId) {
        self.child_edits = self.child_edits.wrapping_add(1);
        self.children.push(child);
    }

    /// Removes a child ID.
    ///
    /// Returns `true` if the child was found and removed.
    pub(crate) fn remove_child(&mut self, child: RenderId) -> bool {
        if let Some(pos) = self.children.iter().position(|&id| id == child) {
            self.child_edits = self.child_edits.wrapping_add(1);
            self.children.remove(pos);
            true
        } else {
            false
        }
    }

    /// Removes all children.
    #[inline]
    pub(crate) fn clear_children(&mut self) {
        self.child_edits = self.child_edits.wrapping_add(1);
        self.children.clear();
    }

    /// Takes the child list out, leaving it empty, for an edit that reads
    /// the tree while it rewrites the list; [`Self::restore_children`] puts
    /// it back.
    #[inline]
    pub(crate) fn take_children(&mut self) -> ChildIds {
        std::mem::take(&mut self.children)
    }

    /// Puts back a list [`Self::take_children`] took.
    #[inline]
    pub(crate) fn restore_children(&mut self, children: ChildIds) {
        self.child_edits = self.child_edits.wrapping_add(1);
        self.children = children;
    }

    // ========================================================================
    // Depth Access
    // ========================================================================

    /// Returns the depth in the tree.
    #[inline]
    #[must_use]
    pub fn depth(&self) -> u16 {
        self.depth
    }

    /// Sets the depth. Only the render tree's edge primitives write it, and
    /// a node whose ancestry changed forgets its layout-walk epoch with it.
    #[inline]
    pub(crate) fn set_depth(&mut self, depth: u16) {
        self.depth = depth;
        self.layout_walk = 0;
    }

    /// The layout-mark walk epoch this node was last passed in.
    #[inline]
    pub(crate) fn layout_walk(&self) -> u64 {
        self.layout_walk
    }

    /// Records that a layout-mark walk in `epoch` passed this node.
    #[inline]
    pub(crate) fn set_layout_walk(&mut self, epoch: u64) {
        self.layout_walk = epoch;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_edit_of_the_child_list_changes_the_count_of_edits() {
        let mut links = NodeLinks::new();
        let child = RenderId::new_gen(0, flui_foundation::generation::Generation::FIRST);
        let mut seen = vec![links.child_edits()];
        let mut edited = |links: &NodeLinks| {
            assert!(!seen.contains(&links.child_edits()), "{seen:?}");
            seen.push(links.child_edits());
        };
        links.add_child(child);
        edited(&links);
        assert!(links.remove_child(child));
        edited(&links);
        let taken = links.take_children();
        links.restore_children(taken);
        edited(&links);
        links.clear_children();
        edited(&links);

        let before = links.child_edits();
        assert!(!links.remove_child(child));
        assert_eq!(links.child_edits(), before, "nothing was removed");
    }
}
