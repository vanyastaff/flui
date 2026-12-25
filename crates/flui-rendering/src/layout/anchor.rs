//! Where a node says which one it is.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::RenderId;

/// A slot that names one mounted node of the render tree.
///
/// Code outside the tree (a route, a focus node, an overlay) measures a subtree by its id, which
/// exists only while the node is mounted. It keeps one clone of the anchor and the node's
/// configuration another; with the hook [`Hooks::identity`](super::Hooks::identity) the node names
/// itself there from its insertion to its removal, so an id that is read is never a stale one.
///
/// Two anchors are equal when they are the same slot. The slot is owner-thread state (ADR-0323
/// §1): neither `Send` nor `Sync`.
#[derive(Clone, Default)]
pub struct SubtreeAnchor {
    published: Rc<Cell<Option<RenderId>>>,
}

impl SubtreeAnchor {
    /// An anchor naming nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The node it names, or `None` while there is none.
    ///
    /// A named node is in the tree. It may not be laid out yet: ask
    /// [`PipelineOwner::box_size`](crate::pipeline::PipelineOwner::box_size), which answers `None`
    /// before the first layout commits.
    #[must_use]
    pub fn get(&self) -> Option<RenderId> {
        self.published.get()
    }

    /// Whether it names a node.
    #[must_use]
    pub fn is_anchored(&self) -> bool {
        self.get().is_some()
    }

    /// Names the node `id`, in place of the one it named.
    ///
    /// A [`RenderBox`](crate::traits::RenderBox) or a
    /// [`RenderSliver`](crate::traits::RenderSliver) calls it when it is attached. A configuration
    /// has the hook in place of the call.
    pub fn publish(&self, id: RenderId) {
        self.published.set(Some(id));
    }

    /// Stops naming the node `id`. One that names another node by now keeps it.
    pub fn withdraw(&self, id: RenderId) {
        if self.published.get() == Some(id) {
            self.published.set(None);
        }
    }

    /// Moves the name of the mounted node `id` from the anchor `from` to the anchor `to`. The
    /// same slot is left as it is, so a node that lost it to a newer one does not take it back.
    pub fn hand_over(from: Option<&Self>, to: Option<&Self>, id: RenderId) {
        if from == to {
            return;
        }
        if let Some(from) = from {
            from.withdraw(id);
        }
        if let Some(to) = to {
            to.publish(id);
        }
    }
}

impl PartialEq for SubtreeAnchor {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.published, &other.published)
    }
}

impl Eq for SubtreeAnchor {}

impl fmt::Debug for SubtreeAnchor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubtreeAnchor")
            .field("render_id", &self.get())
            .finish()
    }
}
