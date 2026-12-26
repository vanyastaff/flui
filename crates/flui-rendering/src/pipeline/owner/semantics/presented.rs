//! Whether the semantics walk reaches one render node from another.

use flui_foundation::RenderId;

use super::clips::visits_child_for_semantics;
use crate::pipeline::PipelineOwner;

impl PipelineOwner {
    /// Whether what stands between `within` and `id`, both included, presents `id` to assistive
    /// technology: no node leaves its subtree out of the semantics tree, none has a paint that
    /// panicked, and each shows the child towards `id`
    /// ([`visits_child_for_semantics`](crate::traits::RenderObject::visits_child_for_semantics)).
    ///
    /// The answer is that of the render objects as they are now, and is there whether or not the
    /// owner collects semantics. It says nothing of layout, so a node that waits for its first one
    /// is presented, nor of what is above `within`, such as a dialog that takes the reader away
    /// from the whole page. `false` where `within` is not `id` or a node above it. Costs the nodes
    /// between the two.
    #[must_use]
    pub fn presents_to_semantics(&self, id: RenderId, within: RenderId) -> bool {
        let tree = self.render_tree();
        let mut at = id;
        loop {
            let Some(node) = tree.get(at) else {
                return false;
            };
            if node.excludes_semantics_subtree() || self.paint_poison.contains(at) {
                return false;
            }
            if at == within {
                return true;
            }
            let Some(parent_id) = tree.parent(at) else {
                return false;
            };
            let (Some(parent), Some(slot)) = (tree.get(parent_id), tree.child_index(parent_id, at))
            else {
                return false;
            };
            if !visits_child_for_semantics(parent, slot) {
                return false;
            }
            at = parent_id;
        }
    }
}
