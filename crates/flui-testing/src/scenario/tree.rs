//! Reads of a whole semantics [`Tree`] that [`Tester::snapshot`](super::Tester::snapshot)
//! returned: the children of one node, and every node below the window's root in tree order.
//!
//! A located [`Node`] says nothing of its children ([`Tester::read`](super::Tester::read) and
//! [`Tester::find_all`](super::Tester::find_all) answer one node), so a test that says what a node
//! holds, or that a view forms exactly the nodes it names, reads the snapshot through these.

use flui_protocol::tree::{ElementId, Node, Place, Tree};
use flui_protocol::wire::Role;

/// The children of the node `id` in `tree`, as a read of the whole tree reports them; `None`
/// when no node of the tree is `id`.
#[must_use]
pub fn children_of(tree: &Tree, id: ElementId) -> Option<Vec<&Node>> {
    let parent = tree.nodes.iter().find(|node| node.id == id)?;
    Some(parent.children().map(Place::node).collect())
}

/// Every node of `tree` other than a window's root, in tree order (each node before its
/// children).
#[must_use]
pub fn nodes_below_window(tree: &Tree) -> Vec<&Node> {
    let nodes = tree.nodes.iter().map(Place::node);
    nodes.filter(|node| node.role != Role::Window).collect()
}
