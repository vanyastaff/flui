//! Whether the render objects between two nodes present the lower one to the semantics walk.

use flui_foundation::RenderId;

use super::clips::visits_child_for_semantics;
use super::presents_children;
use crate::pipeline::PipelineOwner;

impl PipelineOwner {
    /// Whether what stands above `id`, up to `within` and with it, presents `id` to assistive
    /// technology: no node there leaves its subtree out of the semantics tree, none has a paint that
    /// panicked, and each shows the child towards `id`
    /// ([`visits_child_for_semantics`](crate::traits::RenderObject::visits_child_for_semantics)).
    ///
    /// `id` itself is not asked the first two. They keep the walk from the children of a node, and
    /// the node is read with what it says of itself (ADR-0478 §4), so a node is presented within
    /// itself.
    ///
    /// The answer is that of the render objects as they are now, and is there whether or not the
    /// owner collects semantics. The walk also leaves out what the last layout did not place, what a
    /// clip leaves nothing of and what a later sibling blocks; none of these is asked here, so a node
    /// that waits for its first layout is presented. Nor is what is above `within`, such as a dialog
    /// that takes the reader away from the whole page. `false` where `within` is not `id` or a node
    /// above it. Costs the nodes between the two.
    #[must_use]
    pub fn presents_to_semantics(&self, id: RenderId, within: RenderId) -> bool {
        let tree = self.render_tree();
        if tree.get(id).is_none() {
            return false;
        }
        let mut at = id;
        while at != within {
            let Some(parent_id) = tree.parent(at) else {
                return false;
            };
            let (Some(parent), Some(slot)) = (tree.get(parent_id), tree.child_index(parent_id, at))
            else {
                return false;
            };
            if !presents_children(parent_id, parent, &self.paint_poison)
                || !visits_child_for_semantics(parent, slot)
            {
                return false;
            }
            at = parent_id;
        }
        true
    }
}
