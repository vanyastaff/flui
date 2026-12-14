//! The compositor tree.

// The tree-side reads of the retained scene's rules: the oracles its own
// reads are compared against.
#[cfg(any(test, feature = "testing"))]
mod annotations;
#[cfg(any(test, feature = "testing"))]
mod follower;
mod layer_tree;
#[cfg(any(test, feature = "testing"))]
mod stamp;

#[cfg(any(test, feature = "testing"))]
pub use follower::{leader_origin, resolve_follower_transform};
pub use layer_tree::{LayerNode, LayerTree};
#[cfg(any(test, feature = "testing"))]
pub use stamp::{BoundaryStamp, ContentToken, StampedNode, StampedTree};
