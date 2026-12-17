//! The render objects whose paint panicked and has not succeeded since (ADR-0478 §3).
//!
//! The paint walk is the one writer: a pass commits the nodes it caught and lets go of the
//! poisoned nodes that painted without a panic. A node in the table is painted again only when
//! it carries an invalidation of its own (a paint mark of it, a layout of it, a
//! composited-layer update of it); otherwise the walk fills its box and leaves its subtree out.
//! `LayoutPoison` is the layout phase's table, and neither reads the other: a node poisoned in
//! both phases has an entry in each, and each phase lifts only its own.

use flui_foundation::RenderId;
use rustc_hash::FxHashSet;

/// The render objects whose last paint panicked.
#[derive(Debug, Default)]
pub(super) struct PaintPoison {
    nodes: FxHashSet<RenderId>,
}

impl PaintPoison {
    /// Whether `id`'s last paint panicked.
    pub(super) fn contains(&self, id: RenderId) -> bool {
        !self.nodes.is_empty() && self.nodes.contains(&id)
    }

    /// Whether no node is poisoned: the frame reads nothing of the table then.
    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The commit of a pass: `caught` enter the table and `recovered` leave it, and `changed`
    /// hears each node that entered or left.
    pub(super) fn commit(
        &mut self,
        caught: impl IntoIterator<Item = RenderId>,
        recovered: impl IntoIterator<Item = RenderId>,
        mut changed: impl FnMut(RenderId),
    ) {
        for id in caught {
            if self.nodes.insert(id) {
                changed(id);
            }
        }
        for id in recovered {
            if self.nodes.remove(&id) {
                changed(id);
            }
        }
    }

    /// Forgets the nodes that left the tree.
    pub(super) fn evict(&mut self, removed: impl IntoIterator<Item = RenderId>) {
        if self.nodes.is_empty() {
            return;
        }
        for id in removed {
            self.nodes.remove(&id);
        }
    }

    /// Lifts every node's poison: a hot reload may have replaced the code that panicked.
    pub(super) fn clear(&mut self) {
        self.nodes.clear();
    }
}
