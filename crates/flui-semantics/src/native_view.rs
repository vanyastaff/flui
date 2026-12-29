//! Where a view of the system stands in the published tree (ADR-0577 §7).
//!
//! AccessKit has a word for it: a node may graft another tree, whose root is then its one child.
//! The tree of a system's view is the system's, so FLUI publishes the graft and no tree, and the
//! host puts the view there.

use accesskit::{Node, TreeId, Uuid};
use flui_foundation::NativeViewId;

/// Tells a native view's tree from any other: "flui-nv" and a separator.
const NATIVE_VIEWS: u64 = u64::from_be_bytes(*b"flui-nv\0");

/// The tree a node grafts where `view` stands.
pub(crate) fn native_view_tree(view: NativeViewId) -> TreeId {
    TreeId(Uuid::from_u64_pair(NATIVE_VIEWS, view.get()))
}

/// The native view that stands at `node`, by [the raw value](NativeViewId::get) of its id in the
/// window `node` was published for.
///
/// A host puts what the view tells the screen reader in the node's place.
#[must_use]
pub fn grafted_native_view(node: &Node) -> Option<u64> {
    let (kind, view) = node.tree_id()?.0.as_u64_pair();
    (kind == NATIVE_VIEWS).then_some(view)
}
