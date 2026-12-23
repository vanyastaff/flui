//! Two readings of one window's tree, compared.
//!
//! The element id is generational: a node whose slot was reused is a different id, `gone` and
//! `appeared`, never a change.

use super::{ChangedField, NodeChange, SnapshotDelta};
use crate::tree::{ElementId, ElementRef, Node, Tree, TreeRevision, WindowId};

/// The most nodes one side of a comparison holds: a read made to be compared asks for this many,
/// and the delta of a tree with more says it is `truncated`.
pub const SNAPSHOT_NODES: usize = 4096;

/// The most nodes one action's delta reports across appeared, gone and changed; past it the delta
/// is `truncated` and the caller reads the tree.
pub const DELTA_NODES: usize = 256;

/// The tree of one window at one revision, flattened to be compared with a later one.
#[derive(Debug, Clone)]
pub struct TreeSnapshot {
    window: WindowId,
    revision: TreeRevision,
    /// The nodes without children, in tree order.
    nodes: Vec<Node>,
    /// Where each id stands in `nodes`, by id.
    places: Vec<(ElementId, usize)>,
    /// The read stopped at its node budget.
    truncated: bool,
}

impl TreeSnapshot {
    /// The reading `tree` of `window`: one read with [`SNAPSHOT_NODES`] at most.
    #[must_use]
    pub fn new(window: WindowId, tree: Tree) -> Self {
        fn flatten(nodes: Vec<Node>, out: &mut Vec<Node>) {
            for mut node in nodes {
                let children = std::mem::take(&mut node.children);
                node.omitted_children = None;
                node.children_unread = false;
                out.push(node);
                flatten(children, out);
            }
        }
        // `count` is what the sender said, so it reserves no more than a read may hold.
        let mut nodes = Vec::with_capacity(tree.count.min(SNAPSHOT_NODES));
        flatten(tree.roots, &mut nodes);
        let mut places: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(place, node)| (node.id, place))
            .collect();
        places.sort_unstable();
        Self {
            window,
            revision: tree.revision.unwrap_or(TreeRevision::ZERO),
            nodes,
            places,
            truncated: tree.truncated,
        }
    }

    /// The revision of the window's tree this was read on; [`TreeRevision::ZERO`] from a reader
    /// that keeps none.
    #[must_use]
    pub const fn revision(&self) -> TreeRevision {
        self.revision
    }

    /// What differs between this reading and `later`, which must be of the same window.
    /// Bounds-only changes are left out unless `bounds`, so a scroll does not flood the delta. At
    /// most `cap` nodes are reported across `appeared`, `gone` and `changed`; past it the delta is
    /// `truncated` and the caller reads the tree.
    #[must_use]
    pub fn delta_to(&self, later: &Self, bounds: bool, cap: usize) -> SnapshotDelta {
        let mut delta = SnapshotDelta::new(self.revision, later.revision);
        delta.truncated = self.truncated || later.truncated;
        let mut room = cap;
        let mut take = |delta: &mut SnapshotDelta| {
            if room == 0 {
                delta.truncated = true;
                false
            } else {
                room -= 1;
                true
            }
        };
        for node in &later.nodes {
            match self.node(node.id) {
                Some(before) if before.role == node.role => {
                    let changed = changed_fields(before, node, bounds);
                    if !changed.is_empty() && take(&mut delta) {
                        delta.changed.push(NodeChange::new(node.clone(), changed));
                    }
                }
                // A node whose role changed is a different kind of element under the same id: it
                // appeared.
                _ => {
                    if take(&mut delta) {
                        delta.appeared.push(node.clone());
                    }
                }
            }
        }
        for node in &self.nodes {
            if later.node(node.id).is_none() && take(&mut delta) {
                delta.gone.push(ElementRef::new(self.window, node.id));
            }
        }
        delta
    }

    fn node(&self, id: ElementId) -> Option<&Node> {
        self.places
            .binary_search_by_key(&id, |&(id, _)| id)
            .ok()
            .map(|found| &self.nodes[self.places[found].1])
    }
}

/// The fields of `after` that differ from `before`, in the vocabulary's order.
fn changed_fields(before: &Node, after: &Node, bounds: bool) -> Vec<ChangedField> {
    let mut changed = Vec::new();
    if before.name != after.name {
        changed.push(ChangedField::Name);
    }
    if before.value != after.value {
        changed.push(ChangedField::Value);
    }
    if before.description != after.description {
        changed.push(ChangedField::Description);
    }
    if (
        before.disabled,
        before.focused,
        before.focusable,
        before.checked,
        before.expanded,
        before.selected,
        before.level,
    ) != (
        after.disabled,
        after.focused,
        after.focusable,
        after.checked,
        after.expanded,
        after.selected,
        after.level,
    ) {
        changed.push(ChangedField::State);
    }
    if before.actions != after.actions {
        changed.push(ChangedField::Actions);
    }
    if bounds && (before.rect != after.rect || before.surface_rect != after.surface_rect) {
        changed.push(ChangedField::Bounds);
    }
    changed
}
