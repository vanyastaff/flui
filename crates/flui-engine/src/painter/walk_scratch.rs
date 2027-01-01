//! Reusable scratch buffers for `layers::walk::walk_scene_with_scratch`, kept
//! on `FramePainter` so warm walks deeper than eight boundaries allocate
//! nothing (ADR-0463 §6, ADR-0458 §3 M13).

use flui_layer::{EntryIndex, SceneNodeId, SubtreeCullScratch};
use smallvec::SmallVec;

/// One frame of the explicit version walk stack.
pub(crate) enum WalkVisit {
    /// A node, entered at its placement.
    Node(SceneNodeId),
    /// The rest of a node's entries from `next`, under the effects `open`, all
    /// entered, innermost last.
    Entries {
        node: SceneNodeId,
        next: usize,
        /// Where they end: the node's last, or the last under the layer the walk starts at.
        end: usize,
        /// Whether all the node draws lands in the rect the walk asks about, so that it asks about
        /// no entry outside an effect.
        held: bool,
        open: SmallVec<[EntryIndex; 8]>,
    },
    /// A node's exit, after its entries.
    Leave(SceneNodeId),
}

/// Reusable scratch buffers for `walk_scene_with_scratch`.
#[derive(Default)]
pub(crate) struct WalkScratch {
    pub(crate) cull: SubtreeCullScratch,
    pub(crate) stack: Vec<WalkVisit>,
}
