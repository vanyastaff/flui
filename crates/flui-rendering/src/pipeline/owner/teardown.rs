//! A teardown: the render nodes of a subtree of elements that unmount
//! together, each of which leaves the tree with its nearest removed ancestor.
//!
//! Elements unmount deepest first, and each removes its own render object, so
//! without a teardown a row of `k` render nodes is taken out of the tree `k`
//! times: every removal collects a subtree, evicts it from the dirty sets,
//! edits its parent's child list and marks that parent, which is the next to
//! go. Inside a teardown a member whose parent is also a member stays in
//! place, and the parent's removal takes it with the rest of the subtree, as
//! Flutter detaches only the topmost render object of a removed element
//! subtree and disposes the rest in place.

use flui_foundation::RenderId;

use crate::storage::ResolvedId;

use super::PipelineOwner;
use super::removed_nodes::RemovedNodes;

/// The teardown open on an owner. One owner for this state: it changes only
/// in `PipelineOwner`'s teardown methods.
#[derive(Debug, Default)]
pub(super) struct Teardown {
    open: bool,
    /// The render nodes of the elements the teardown unmounts, empty between
    /// teardowns and kept for its room. Each of those elements asks for its
    /// node and for that node's parent, so the tree marks the slots of the
    /// members ([`RenderTree::set_in_teardown`]) and the answer searches
    /// nothing. A member is an id the tree held when the teardown opened
    /// (ADR-0565 §2).
    ///
    /// [`RenderTree::set_in_teardown`]: crate::storage::RenderTree::set_in_teardown
    members: Vec<ResolvedId>,
}

impl Teardown {
    /// Gives back the members' buffer, unless a teardown is using it.
    pub(super) fn release_room(&mut self) {
        if !self.open {
            self.members = Vec::new();
        }
    }

    /// The members the buffer has room for, 0 once it holds no memory.
    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.members.capacity()
    }
}

/// The members a teardown's buffer keeps room for once it closes.
const KEPT_MEMBERS: usize = 512;

impl PipelineOwner {
    /// Opens a teardown of `members`, which lasts until
    /// [`end_teardown`](Self::end_teardown), and returns whether it did: one
    /// already open stays the open one, and this scope's removals take their
    /// nodes out at once.
    pub(super) fn begin_teardown(&mut self, members: &[RenderId]) -> bool {
        if self.teardown.open {
            return false;
        }
        // A resolve that panics (a fixture id in a testing build) leaves the teardown closed with
        // the members before it marked; the next one starts from none.
        self.forget_members();
        for &id in members {
            // An id the tree does not hold (another owner's, a removed node's) is no member.
            if let Some(resolved_id) = self.render_tree.resolved_id(id) {
                self.teardown.members.push(resolved_id);
                self.render_tree.set_in_teardown(id, true);
            }
        }
        self.teardown.open = true;
        true
    }

    /// Whether the open teardown takes `id` out with its parent, so that
    /// removing it now would only be repeated. An id or a parent that left the
    /// tree is not taken, and a parent that left takes nothing with it.
    pub(super) fn teardown_takes(&self, id: RenderId) -> bool {
        self.teardown.open && self.render_tree.in_teardown_with_parent(id)
    }

    /// Closes the open teardown and removes each member still in the tree (one
    /// whose element left its render object for an ancestor that then kept
    /// its own), whatever the hooks of another do. Hands back the removed
    /// nodes, which the caller destroys.
    pub(super) fn end_teardown(&mut self) -> RemovedNodes {
        self.teardown.open = false;
        let mut removed = self.start_removal();
        let mut members = std::mem::take(&mut self.teardown.members);
        for resolved_id in members.drain(..) {
            let id = resolved_id.id();
            if self.render_tree.contains(id) {
                self.remove_into(id, &mut removed);
            }
        }
        members.shrink_to(KEPT_MEMBERS);
        self.teardown.members = members;
        removed
    }

    /// Closes the open teardown, if any, without removing anything: its scope
    /// unwound, so the members that are still in the tree belong to elements
    /// that never finished unmounting, and they stay with them.
    pub(super) fn abandon_teardown(&mut self) {
        self.teardown.open = false;
        self.forget_members();
    }

    /// Leaves no member, and no slot marked as one.
    fn forget_members(&mut self) {
        for resolved_id in self.teardown.members.drain(..) {
            self.render_tree.set_in_teardown(resolved_id.id(), false);
        }
    }
}
