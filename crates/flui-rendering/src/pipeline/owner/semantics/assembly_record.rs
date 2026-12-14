//! What the last semantics pass assembled, read by tests that hold a pass's cost: the plan it
//! committed and how many semantics nodes that plan built.

use flui_foundation::RenderId;
use flui_foundation::arena::FrameArena;

use super::{BuiltSemanticsNode, PipelineOwner, SemanticsPlan, SemanticsSource};

/// How a semantics pass built the nodes it committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticsAssemblyKind {
    /// The whole tree, assembled from the root: a pass over an empty tree or after the root
    /// left the slot, or one whose grafts could not be proved to give the rebuild's tree.
    WholeTree,
    /// The subtrees under `anchors` anchors, each re-assembled and grafted into its slot: the
    /// anchors of the pass's marks and of the moved subtrees it places.
    Grafts {
        /// The top-most anchors the pass re-assembled.
        anchors: usize,
        /// Of `anchors`, those the pass placed: a node that formed a semantics node last pass
        /// inside a subtree that moved with no configuration changed, re-assembled in its own
        /// slot rather than through the node above it, and not marked itself.
        placed: usize,
    },
}

/// What one semantics pass assembled and committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticsAssembly {
    /// The plan the pass committed.
    pub kind: SemanticsAssemblyKind,
    /// The semantics nodes the plan built: every node of the tree for
    /// [`WholeTree`](SemanticsAssemblyKind::WholeTree), the nodes under the anchors for
    /// [`Grafts`](SemanticsAssemblyKind::Grafts).
    pub nodes: usize,
}

impl SemanticsAssembly {
    /// The plan's kind and the nodes it holds; `placed` and `marked` are the placement anchors
    /// and the marks the plan was made from, and the count's stack comes from `scratch`.
    pub(super) fn of(
        plan: &SemanticsPlan<'_>,
        placed: &[RenderId],
        marked: &[RenderId],
        scratch: &FrameArena,
    ) -> Self {
        match plan {
            SemanticsPlan::Rebuild(root) => Self {
                kind: SemanticsAssemblyKind::WholeTree,
                nodes: root.as_deref().map_or(0, |root| built_nodes(root, scratch)),
            },
            SemanticsPlan::Graft(grafts) => Self {
                kind: SemanticsAssemblyKind::Grafts {
                    anchors: grafts.len(),
                    placed: grafts
                        .iter()
                        .filter(|(_, built)| match &built.source {
                            SemanticsSource::Render(anchor) => {
                                placed.contains(anchor) && !marked.contains(anchor)
                            }
                            SemanticsSource::Region(_) => false,
                        })
                        .count(),
                },
                nodes: grafts
                    .iter()
                    .map(|(_, built)| built_nodes(built, scratch))
                    .sum(),
            },
        }
    }
}

/// The nodes of `root`'s subtree, `root` included; walked with a stack of its own in `scratch`,
/// since a built tree is as deep as the render tree that formed it.
fn built_nodes(root: &BuiltSemanticsNode<'_>, scratch: &FrameArena) -> usize {
    let mut count = 0;
    let mut pending = Vec::new_in(scratch);
    pending.push(root);
    while let Some(node) = pending.pop() {
        count += 1;
        pending.extend(node.children.iter());
    }
    count
}

impl PipelineOwner {
    /// What the last semantics pass that ran assembled and committed; `None` when it committed
    /// no plan: it found nothing to assemble, only re-published, or failed.
    #[must_use]
    pub fn last_semantics_assembly(&self) -> Option<SemanticsAssembly> {
        self.last_semantics_assembly
    }
}
