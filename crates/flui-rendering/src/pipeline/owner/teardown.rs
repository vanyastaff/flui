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

use flui_foundation::{RenderId, SlotSet};

use crate::storage::Held;

use super::PipelineOwner;
use super::removed_nodes::RemovedNodes;

/// The teardown open on an owner. One owner for this state: it changes only
/// in `PipelineOwner`'s teardown methods.
#[derive(Debug, Default)]
pub(super) struct Teardown {
    open: bool,
    /// The render nodes of the elements the teardown unmounts, empty between
    /// teardowns and kept for its room. Each of those elements asks for its
    /// node and for that node's parent, so the answer costs no search. A member
    /// is an id the tree held when the teardown opened (ADR-0565 §2).
    members: SlotSet<Held>,
}

impl Teardown {
    /// Gives back the members' buffer, unless a teardown is using it.
    pub(super) fn release_room(&mut self) {
        if !self.open {
            self.members = SlotSet::new();
        }
    }

    /// The members the buffer has room for, 0 once it holds no memory.
    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.members.capacity()
    }
}

impl PipelineOwner {
    /// Opens a teardown of `members`, which lasts until
    /// [`end_teardown`](Self::end_teardown), and returns whether it did: one
    /// already open stays the open one, and this scope's removals take their
    /// nodes out at once.
    pub(super) fn begin_teardown(&mut self, members: &[RenderId]) -> bool {
        if self.teardown.open {
            return false;
        }
        // An id the tree does not hold (another owner's, a removed node's) is no member, and
        // evicts no member of its slot. The teardown opens once every member is in: a resolve
        // that panics (a fixture id in a testing build) leaves it closed, and the next one starts
        // from no members.
        self.teardown.members.clear();
        for &id in members {
            if let Some(held) = self.render_tree.held(id) {
                self.teardown.members.insert(held);
            }
        }
        self.teardown.open = true;
        true
    }

    /// Whether the open teardown takes `id` out with its parent, so that
    /// removing it now would only be repeated.
    pub(super) fn teardown_takes(&self, id: RenderId) -> bool {
        let Teardown { open, members } = &self.teardown;
        // Kept state is asked with what resolves now: an id or a parent that left the tree is
        // not taken, and a parent that left takes nothing with it.
        *open
            && self
                .render_tree
                .held(id)
                .is_some_and(|held| members.contains(held))
            && self
                .render_tree
                .parent(id)
                .and_then(|parent| self.render_tree.held(parent))
                .is_some_and(|parent| members.contains(parent))
    }

    /// Closes the open teardown and removes each member still in the tree (one
    /// whose element left its render object for an ancestor that then kept
    /// its own), whatever the hooks of another do. Hands back the removed
    /// nodes, which the caller destroys.
    pub(super) fn end_teardown(&mut self) -> RemovedNodes {
        let mut members = std::mem::take(&mut self.teardown).members;
        let mut removed = self.start_removal();
        for held in members.as_slice() {
            let id = held.id();
            if self.render_tree.contains(id) {
                self.remove_into(id, &mut removed);
            }
        }
        members.clear();
        self.teardown.members = members;
        removed
    }

    /// Closes the open teardown, if any, without removing anything: its scope
    /// unwound, so the members that are still in the tree belong to elements
    /// that never finished unmounting, and they stay with them.
    pub(super) fn abandon_teardown(&mut self) {
        self.teardown.open = false;
        self.teardown.members.clear();
    }
}
