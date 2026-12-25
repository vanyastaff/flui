//! What the nodes of one removal leave behind, on its way to being destroyed.

use flui_foundation::panic::FirstPanic;

use crate::storage::RemovedNode;

/// What is left of the nodes a removal took out of the tree, children first, and the first
/// panic raised while they left it.
///
/// Every node of a removed subtree leaves the tree whatever its hooks do: a
/// panic of one node's `detach` is held here while the rest detach and the
/// owner's records are evicted, and goes on from [`Self::destroy`], once there
/// is nothing left to undo.
#[derive(Debug, Default)]
#[must_use = "`destroy` drops the nodes and resumes the panic held for them"]
pub(super) struct RemovedNodes {
    pub(super) nodes: Vec<RemovedNode>,
    pub(super) failure: FirstPanic,
}

impl RemovedNodes {
    /// How many nodes left the tree.
    pub(super) fn count(&self) -> usize {
        self.nodes.len()
    }

    /// Drops the nodes and returns their emptied buffer.
    ///
    /// A render object's destructor runs here, against a tree and an owner
    /// that no longer hold it (ADR-0252, ADR-0287).
    ///
    /// # Panics
    ///
    /// Resumes the first panic of the removal: one of a `detach`, of the wake
    /// of the former parent, or of a destructor.
    pub(super) fn destroy(self) -> Vec<RemovedNode> {
        let Self {
            mut nodes,
            mut failure,
        } = self;
        if *flui_foundation::wip_drop::LATER {
            WIP_BIN.with_borrow_mut(|bin| bin.append(&mut nodes));
        }
        // One at a time: two destructors that panic in one unwind abort.
        for node in nodes.drain(..) {
            failure.retire(node);
        }
        failure.resume();
        nodes
    }

    /// Destroys the node of a refused insertion and resumes the panic that
    /// refused it.
    pub(super) fn refuse(self) -> ! {
        let _ = self.destroy();
        unreachable!("BUG: a refused insertion holds the panic that refused it")
    }
}

thread_local! { static WIP_BIN: std::cell::RefCell<Vec<RemovedNode>> = const { std::cell::RefCell::new(Vec::new()) }; }
#[doc(hidden)]
pub fn wip_empty_bin(portion: usize) -> bool {
    let tail = WIP_BIN.with_borrow_mut(|bin| bin.split_off(bin.len().saturating_sub(portion)));
    !tail.is_empty()
}
