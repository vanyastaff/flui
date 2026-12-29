//! The transforms a sliver's layout placed its children under (ADR-0544 §1).
//!
//! Few nodes have one, so the matrix is kept beside the slab and a node keeps one bit of its
//! [`RenderFlags`](super::RenderFlags), which every reader tests before it looks here. The two are
//! written together by [`ChildTransforms::write`] alone.

use flui_foundation::RenderId;
use flui_foundation::geometry::Matrix4;
use rustc_hash::FxHashMap;

use super::node::RenderNode;

/// The transform of each child that is placed under one, by the child.
#[derive(Debug, Default)]
pub(crate) struct ChildTransforms {
    by_child: FxHashMap<RenderId, Matrix4>,
}

impl ChildTransforms {
    /// The transform `child` is placed under, as a map of the plane
    /// ([`Matrix4::flattened`]); `None` where its parent only offsets it.
    #[inline]
    pub(super) fn of(&self, id: RenderId, child: &RenderNode) -> Option<Matrix4> {
        if child.is_placed_under_transform() {
            self.by_child.get(&id).copied()
        } else {
            None
        }
    }

    /// Commits `transform` as the one `child` is placed under, `None` for a child its parent only
    /// offsets.
    pub(crate) fn write(&mut self, id: RenderId, child: &RenderNode, transform: Option<Matrix4>) {
        if let Some(transform) = transform {
            self.by_child.insert(id, transform.flattened());
        } else if child.is_placed_under_transform() {
            self.by_child.remove(&id);
        } else {
            return;
        }
        child.set_placed_under_transform(transform.is_some());
    }

    /// Drops the transform of a node that leaves the tree.
    pub(super) fn forget(&mut self, id: RenderId) {
        if !self.by_child.is_empty() {
            self.by_child.remove(&id);
        }
    }

    #[cfg(any(test, feature = "testing"))]
    pub(super) fn clear(&mut self) {
        self.by_child.clear();
    }

    /// How many children are placed under a transform.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.by_child.len()
    }
}
