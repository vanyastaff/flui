//! The identity a repaint boundary stamps on its layer: which boundary, and
//! which version of its content.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use flui_foundation::{LayerId, RenderId};

use super::layer_tree::{LayerNode, LayerTree};
use crate::layer::Layer;

/// One version of a repaint boundary's painted content.
///
/// The paint pass certifies it: a boundary keeps its token for exactly as long
/// as it is neither queued for paint nor for a layer update and still has a
/// retained capture, and receives a freshly minted one otherwise
/// (`flui-rendering`'s `ARCHITECTURE.md`, "Paint certifies a boundary's content
/// token"). Two tokens compare equal only when they are clones of one mint, so
/// equality means "the paint pass vouched that nothing under this boundary's
/// own region changed".
///
/// Pointer identity of the pictures cannot answer that question: an outer
/// boundary re-records its inline pictures whenever a nested boundary is
/// dirty, so its `Arc`s change on frames whose content did not.
///
/// An `Arc` allocation rather than a counter: a counter restarts with every
/// `PipelineOwner`, and a restarted count would let a new tree's first version
/// compare equal to an old tree's. An allocation cannot be reused while any
/// clone is alive, and a differ holds the previous frame's clones for as long
/// as it compares against them, so a token can never alias one it is being
/// compared with.
#[derive(Clone)]
pub struct ContentToken(Arc<()>);

impl ContentToken {
    /// A token equal to no other token alive.
    #[must_use]
    pub fn mint() -> Self {
        Self(Arc::new(()))
    }
}

impl PartialEq for ContentToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ContentToken {}

/// Opaque: an address would make every `Debug` dump of a layer tree differ
/// between runs and between two UI runtimes painting the same thing, and the
/// structural comparisons built on those dumps would stop meaning anything.
impl fmt::Debug for ContentToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ContentToken")
    }
}

/// The stamp a repaint boundary's layer carries: the boundary's [`RenderId`]
/// and the [`ContentToken`] of the content it painted.
///
/// The id pairs the layer with the previous frame's (every frame's `LayerId`s
/// are fresh); the token says whether its content changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundaryStamp {
    render_id: RenderId,
    content: ContentToken,
}

impl BoundaryStamp {
    /// A stamp for `render_id`'s content version `content`.
    #[must_use]
    pub(crate) fn new(render_id: RenderId, content: ContentToken) -> Self {
        Self { render_id, content }
    }

    /// The boundary that painted the layer.
    #[inline]
    #[must_use]
    pub fn render_id(&self) -> RenderId {
        self.render_id
    }

    /// The version of its content.
    #[inline]
    #[must_use]
    pub fn content(&self) -> &ContentToken {
        &self.content
    }
}

/// A [`LayerNode`] paired with an optional [`BoundaryStamp`] for the test
/// damage oracle ([`LayerDiffer`](crate::LayerDiffer)).
#[derive(Debug, Clone)]
pub struct StampedNode {
    node: LayerNode,
    stamp: Option<BoundaryStamp>,
}

impl StampedNode {
    /// Pairs `node` with `stamp`.
    #[must_use]
    pub(crate) fn new(node: LayerNode, stamp: Option<BoundaryStamp>) -> Self {
        Self { node, stamp }
    }
}

impl From<LayerNode> for StampedNode {
    fn from(node: LayerNode) -> Self {
        Self { node, stamp: None }
    }
}

impl From<Layer> for StampedNode {
    fn from(layer: Layer) -> Self {
        Self {
            node: LayerNode::new(layer),
            stamp: None,
        }
    }
}

/// A [`LayerTree`] paired with a dense side table of [`BoundaryStamp`]s for
/// the testing damage oracle.
///
/// Keeping stamps here leaves [`LayerNode`] and [`LayerTree`] free of
/// test-only fields in every build configuration.
#[derive(Debug, Clone)]
pub struct StampedTree {
    tree: LayerTree,
    stamps: Vec<Option<BoundaryStamp>>,
}

impl Default for StampedTree {
    fn default() -> Self {
        Self::from(LayerTree::default())
    }
}

impl From<LayerTree> for StampedTree {
    fn from(tree: LayerTree) -> Self {
        let stamps = vec![None; tree.len()];
        Self { tree, stamps }
    }
}

impl Deref for StampedTree {
    type Target = LayerTree;

    #[inline]
    fn deref(&self) -> &LayerTree {
        &self.tree
    }
}

impl StampedTree {
    /// A stamped tree of one root node.
    #[must_use]
    pub fn new(root: impl Into<StampedNode>) -> Self {
        let root = root.into();
        let tree = LayerTree::new(root.node);
        Self {
            tree,
            stamps: vec![root.stamp],
        }
    }

    /// Appends `node` as the last child of `parent` and records its stamp.
    pub fn push_child(&mut self, parent: LayerId, node: impl Into<StampedNode>) -> LayerId {
        let node = node.into();
        let id = self.tree.push_child(parent, node.node);
        debug_assert_eq!(id.get(), self.stamps.len() + 1);
        self.stamps.push(node.stamp);
        id
    }

    /// The boundary stamp on `id`, if one was recorded.
    #[inline]
    #[must_use]
    pub fn stamp(&self, id: LayerId) -> Option<&BoundaryStamp> {
        self.stamps.get(id.get() - 1).and_then(Option::as_ref)
    }

    /// Borrows the underlying [`LayerTree`].
    #[inline]
    #[must_use]
    pub fn tree(&self) -> &LayerTree {
        &self.tree
    }

    /// Unwraps the underlying [`LayerTree`].
    #[inline]
    #[must_use]
    pub fn into_tree(self) -> LayerTree {
        self.tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_equal_only_as_clones_of_one_mint() {
        let a = ContentToken::mint();
        let b = ContentToken::mint();
        assert_eq!(a, a.clone());
        assert_ne!(a, b);
    }
}
