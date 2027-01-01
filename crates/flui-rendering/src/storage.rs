//! RenderTree - Render object storage in paged slots, with tree operations.
//!
//! This module provides the core storage infrastructure for render objects:
//!
//! - [`RenderTree`]: Slab-based storage with O(1) access by RenderId
//! - [`RenderNode`]: Type-erased enum for heterogeneous tree storage
//! - [`RenderEntry`]: Protocol-specific storage unit
//! - [`NodeLinks`]: Shared tree structure data
//! - [`RenderState`]: Protocol-specific state (geometry, constraints, flags)
//!
//! # Architecture
//!
//! ```text
//! RenderTree
//!   └─ nodes: NodeSlab
//!        └─ RenderNode::Box(RenderEntry<BoxProtocol>)
//!             ├─ render_object: Box<dyn RenderObject<P>>  (owned by value, no lock)
//!             ├─ state: RenderState<BoxProtocol>
//!             │    ├─ flags: RenderFlagsCell
//!             │    ├─ layout: P::LayoutRecord  (last geometry and constraints)
//!             │    └─ offset: OffsetCell
//!             └─ links: NodeLinks
//!                  ├─ parent: Option<RenderId>
//!                  ├─ children: ChildIds (two inline)
//!                  └─ depth: u16
//! ```
//!
//! # Ids
//!
//! A `RenderId` is a sealed generational key: its index names a slab slot, its seal the arena
//! and its count the occupant (ADR-0565), so an id kept past `remove`, or one of another owner,
//! misses instead of naming the node inserted into the same slot later or another owner's node.
//!
//! # Why a separate tree
//!
//! Render objects do not hold parent/child pointers themselves. A separate
//! `RenderTree` structure with Slab storage gives:
//! - O(1) access by ID
//! - Pages of contiguous slots, and no copy as the tree grows
//! - Safe ID-based references (no raw pointers in user code)
//!
//! # Example
//!
//! ```
//! use flui_rendering::storage::RenderTree;
//!
//! // The `PipelineOwner` owns the tree and edits it, marking what each edit
//! // invalidates; code outside this crate only reads it.
//! let tree = RenderTree::try_new().expect("a seal is free");
//! assert!(tree.is_empty());
//! ```

mod child_transforms;
mod entry;
mod erased;
mod flags;
mod links;
mod node;
mod node_slab;
mod state;
mod tree;

// Public exports
pub use entry::RenderEntry;
pub use erased::{
    ErasedConstraints, ErasedConstraintsMismatchError, ErasedGeometry, ErasedGeometryMismatchError,
};
pub use flags::{RenderFlags, RenderFlagsCell};
pub use links::NodeLinks;
pub use node::RenderNode;
pub(crate) use node::{CheckedOutObject, RemovedNode};
pub use state::RenderState;
pub use state::{BoxLayoutCache, IntrinsicDimension, ProtocolLayoutCache};
pub(crate) use state::{BoxLayoutRecord, LayoutRecord, SliverLayoutRecord};
// Type aliases for convenience
pub(crate) use child_transforms::ChildTransforms;
pub(crate) use node_slab::{EnterRefusal, EnteredNode, TreeLease};
pub use state::{BoxRenderState, SliverRenderState};
pub use tree::{ChildrenUpdate, RenderTree};
pub(crate) use tree::{ParentEdge, ResolvedId, SubtreeBuffers};
