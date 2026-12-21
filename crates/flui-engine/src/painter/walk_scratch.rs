//! Reusable scratch buffers for `layers::walk::walk_scene_with_scratch`, kept
//! on `FramePainter` so warm walks deeper than eight boundaries allocate
//! nothing (ADR-0463 §6, ADR-0458 §3 M13).

use flui_layer::{EntryIndex, SceneNodeId, SubtreeCullScratch};
use smallvec::SmallVec;

/// An effect entry a node's walk has opened: whether its `enter` descended,
/// so its exit runs and the entries under it are visited.
#[derive(Clone, Copy)]
pub(crate) struct WalkOpen {
    pub(crate) entry: EntryIndex,
    pub(crate) entered: bool,
}

/// One frame of the explicit version walk stack.
pub(crate) enum WalkVisit {
    /// A node, entered at its placement.
    Node(SceneNodeId),
    /// The rest of a node's entries from `next`, under the effects `open`.
    Entries {
        node: SceneNodeId,
        next: usize,
        open: SmallVec<[WalkOpen; 8]>,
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
