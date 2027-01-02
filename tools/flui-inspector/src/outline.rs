//! What of a tree the inspector lists, and under what: the nodes that were asked for, a chain of
//! only children on one level.
//!
//! An app nests a hundred elements before its first `Text`, each the only child of the one above it.
//! Set in level by level such a chain leaves the pane at its right edge, so a chain is listed as
//! siblings: a level is a place where the tree branches.

use std::sync::Arc;

use flui::widgets::TreeNodeSource;

use crate::tree::{Handle, ListedNodes, Tree};

/// A tree as it is listed.
#[derive(Debug)]
pub(crate) struct Outline {
    tree: Arc<Tree>,
    /// For each node of the tree, the node it is listed under; itself unlisted, the listed node
    /// closest above it.
    under: Vec<Option<usize>>,
    /// For each node of the tree, the nodes listed under it.
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
    /// For each node of the tree, whether it is listed beside the node it is the only child of.
    is_only_child: Vec<bool>,
    /// For each node of the tree, whether its only child is listed beside it.
    has_only_child: Vec<bool>,
}

/// What joins a row to the rows next to it: a chain of only children stands on one level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Chain {
    /// The row above is its parent.
    pub(crate) above: bool,
    /// The row below is its only child.
    pub(crate) below: bool,
}

impl Outline {
    /// The nodes `listed_nodes` of `tree`.
    pub(crate) fn new(tree: Arc<Tree>, listed_nodes: ListedNodes) -> Self {
        let count = tree.len();
        let is_listed = |at: usize| match listed_nodes {
            ListedNodes::All => true,
            ListedNodes::Own => tree.item(at).is_own,
        };
        // The listed node closest above each, and how many have it as theirs.
        let mut above: Vec<Option<usize>> = Vec::with_capacity(count);
        let mut below = vec![0_usize; count];
        for at in 0..count {
            let nearest = tree.parent(at).and_then(|parent| {
                if is_listed(parent) {
                    Some(parent)
                } else {
                    above[parent]
                }
            });
            if is_listed(at)
                && let Some(nearest) = nearest
            {
                below[nearest] += 1;
            }
            above.push(nearest);
        }
        let mut under: Vec<Option<usize>> = Vec::with_capacity(count);
        let mut children = vec![Vec::new(); count];
        let mut roots = Vec::new();
        let mut is_only_child = vec![false; count];
        let mut has_only_child = vec![false; count];
        for (at, &nearest) in above.iter().enumerate() {
            if !is_listed(at) {
                under.push(nearest);
                continue;
            }
            // An only child stands beside its parent, wherever that one is listed.
            let level = nearest.and_then(|parent| {
                if below[parent] == 1 {
                    is_only_child[at] = true;
                    has_only_child[parent] = true;
                    under[parent]
                } else {
                    Some(parent)
                }
            });
            under.push(level);
            match level {
                Some(parent) => children[parent].push(at),
                None => roots.push(at),
            }
        }
        Self {
            tree,
            under,
            children,
            roots,
            is_only_child,
            has_only_child,
        }
    }

    /// Whether it lists none.
    pub(crate) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }

    /// The tree it lists nodes of.
    pub(crate) fn tree(&self) -> &Tree {
        &self.tree
    }

    /// Which of its neighbours on its level `node` makes a chain of only children with.
    pub(crate) fn chain(&self, node: &Handle) -> Chain {
        let Some(at) = self.tree.index_of(node) else {
            return Chain::default();
        };
        Chain {
            above: self.is_only_child[at],
            below: self.has_only_child[at],
        }
    }

    /// The nodes `node` is listed under, the outermost first: what must be open for it to be seen.
    pub(crate) fn on_the_way_to(&self, node: &Handle) -> Vec<Handle> {
        let mut way: Vec<Handle> = std::iter::successors(
            self.tree.index_of(node).and_then(|at| self.under[at]),
            |&at| self.under[at],
        )
        .map(|at| self.tree.item(at).handle.clone())
        .collect();
        way.reverse();
        way
    }

    /// The row `node` is on, counted from the first, where a node's children have rows if it
    /// `is_open`.
    pub(crate) fn row_of(&self, node: &Handle, is_open: impl Fn(&Handle) -> bool) -> Option<usize> {
        let wanted = self.tree.index_of(node)?;
        let mut left: Vec<usize> = self.roots.iter().rev().copied().collect();
        let mut row = 0;
        while let Some(at) = left.pop() {
            if at == wanted {
                return Some(row);
            }
            row += 1;
            if !self.children[at].is_empty() && is_open(&self.tree.item(at).handle) {
                left.extend(self.children[at].iter().rev());
            }
        }
        None
    }

    fn handles(&self, nodes: &[usize]) -> Vec<Handle> {
        nodes
            .iter()
            .map(|&at| self.tree.item(at).handle.clone())
            .collect()
    }

    fn children_of(&self, node: &Handle) -> &[usize] {
        self.tree
            .index_of(node)
            .map_or(&[], |at| self.children[at].as_slice())
    }
}

impl TreeNodeSource for Outline {
    type Node = Handle;

    fn roots(&self) -> Vec<Handle> {
        self.handles(&self.roots)
    }

    fn children(&self, node: &Handle) -> Vec<Handle> {
        self.handles(self.children_of(node))
    }

    fn has_children(&self, node: &Handle) -> bool {
        !self.children_of(node).is_empty()
    }

    fn is_initially_expanded(&self, _node: &Handle) -> bool {
        true
    }
}
