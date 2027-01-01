//! What a pass retires as it finishes: the nodes no content names any longer, and the records of
//! the boundaries published at them.

use flui_foundation::RenderId;
use flui_layer::SceneNodeId;
use rustc_hash::{FxHashMap, FxHashSet};

use super::super::PipelineOwner;
use super::records::RefreshOutcome;

/// The nodes a finishing pass retires, each once, and the boundaries whose records go with them.
#[derive(Debug, Default)]
pub(super) struct Retiring {
    /// In the order they were found, which is the order the patch retires them in.
    pub(super) nodes: Vec<SceneNodeId>,
    pub(super) found: FxHashSet<SceneNodeId>,
    /// The boundaries whose nodes were found and whose records still stand.
    pub(super) boundaries: Vec<RenderId>,
}

impl Retiring {
    pub(super) fn clear(&mut self) {
        self.nodes.clear();
        self.found.clear();
        self.boundaries.clear();
    }

    /// Whether the pass retires `node`.
    pub(super) fn contains(&self, node: SceneNodeId) -> bool {
        self.found.contains(&node)
    }

    /// Retires `node` unless it is `slotted`, by a content of the pass.
    /// Returns whether it was not retired yet.
    pub(super) fn node(&mut self, node: SceneNodeId, slotted: &FxHashSet<SceneNodeId>) -> bool {
        let found = !slotted.contains(&node) && self.found.insert(node);
        if found {
            self.nodes.push(node);
        }
        found
    }

    /// Retires each boundary of `children`, which a content that is gone slotted, with its record.
    pub(super) fn boundaries(
        &mut self,
        children: impl IntoIterator<Item = (RenderId, SceneNodeId)>,
        slotted: &FxHashSet<SceneNodeId>,
    ) {
        for (child, node) in children {
            if self.node(node, slotted) {
                self.boundaries.push(child);
            }
        }
    }

    /// Drops the record of every boundary retired so far, with the boundaries below it that no
    /// content of the pass slots.
    ///
    /// One the pass served alone, before the content that places it left it out, has a content of
    /// this pass: that content is retired with it, so what it slots is not slotted.
    pub(super) fn drop_records(
        &mut self,
        owner: &PipelineOwner,
        records: &mut FxHashMap<RenderId, Option<RefreshOutcome>>,
        slotted: &mut FxHashSet<SceneNodeId>,
    ) {
        while let Some(id) = self.boundaries.pop() {
            let staged = records.insert(id, None).flatten();
            let committed = owner.boundary_records.get(&id);
            let below = match &staged {
                Some(RefreshOutcome::Repainted(record)) => &record.children[..],
                Some(RefreshOutcome::Patched { .. }) | None => {
                    committed.map_or(&[][..], |record| &record.children[..])
                }
            };
            if staged.is_some() {
                for (_, node) in below {
                    slotted.remove(node);
                }
            }
            self.boundaries(below.iter().copied(), slotted);
        }
    }
}
