//! Trees a test lays out, and what it looks up in one it read.

use flui_driver::protocol::tree::{Node, Place, Preorder, Tree};

/// The tree of one window: `root` with `below` directly under it.
pub(crate) fn window_of(root: Node, below: impl IntoIterator<Item = Preorder<Node>>) -> Tree {
    Tree::new(Preorder::under(root, below), false)
}

/// As [`window_of`], with nothing under the nodes `below`.
pub(crate) fn window_of_leaves(root: Node, below: impl IntoIterator<Item = Node>) -> Tree {
    window_of(root, below.into_iter().map(Preorder::leaf))
}

/// The root of the first window.
pub(crate) fn root(tree: &Tree) -> Place<'_, Node> {
    tree.nodes.first().expect("a tree with a root")
}

/// What is directly below the root of the first window.
pub(crate) fn top(tree: &Tree) -> Vec<Place<'_, Node>> {
    root(tree).children().collect()
}

/// Changes what is directly below the root of the first window.
pub(crate) fn rearrange(tree: &mut Tree, change: impl FnOnce(&mut Vec<Preorder<Node>>)) {
    let mut below: Vec<Preorder<Node>> = top(tree).into_iter().map(Place::to_tree).collect();
    change(&mut below);
    tree.nodes = Preorder::under(root(tree).node().clone(), below);
}

fn is_named(node: &Node, identifier: &str) -> bool {
    [&node.identifier, &node.automation_id]
        .into_iter()
        .any(|carried| carried.as_deref() == Some(identifier))
}

/// The first node that carries `identifier`, the app's own or the one the OS gives it.
pub(crate) fn find<'t>(tree: &'t Tree, identifier: &str) -> Option<Place<'t, Node>> {
    tree.nodes.iter().find(|node| is_named(node, identifier))
}

/// The node [`find`] finds, to change it.
pub(crate) fn named<'t>(tree: &'t mut Tree, identifier: &str) -> &'t mut Node {
    tree.nodes
        .iter_mut()
        .find(|node| is_named(node, identifier))
        .unwrap_or_else(|| panic!("a node {identifier:?}"))
}
