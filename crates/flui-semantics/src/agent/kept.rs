//! The published tree, kept between an agent's reads.
//!
//! Every read of an agent asks the tree the adapter holds, through `accesskit_consumer`, and
//! building that from nothing translates and copies every node of the window. A wait reads after
//! every frame, so the tree the last read built is kept, and each publication after it is applied
//! to it as the adapter applies it: bringing the tree up to date costs what the frame changed.
//!
//! A read between a change and the flush that delivers it, and one of a tree that breaks AccessKit's
//! contract, reads a tree built for that state of the owner alone. Every other read of the same
//! state shares it, so what a turn looks for in the window, all its waits together, builds one.
//!
//! A publication that changes the tree and finds no read since the one before drops what is kept,
//! and so does the end of a lease ([`SemanticsOwner::release_agent_tree`]): an idle window holds
//! the copy an attached agent read last until that agent leaves.
//!
//! [`SemanticsOwner::release_agent_tree`]: crate::SemanticsOwner::release_agent_tree

use std::cell::{Cell, Ref, RefCell};

use accesskit::TreeUpdate;
use accesskit_consumer::{NodeRef, Tree, TreeChangeHandler};
use flui_foundation::panic::FirstPanic;

use crate::stamped::Stamp;

/// The trees kept between an agent's reads of one window.
#[derive(Default)]
pub(crate) struct KeptTree {
    /// The tree of the last publication, once something read it.
    delivered: RefCell<Option<Tree>>,
    /// Whether anything read `delivered` since that publication.
    read: Cell<bool>,
    /// The tree of one state of the owner that no publication delivered, or that has no tree by
    /// AccessKit's contract (`None`).
    of_state: RefCell<Option<(Stamp, Option<Tree>)>>,
}

/// Which tree a read asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// The one the last publication left the adapter with.
    Delivered,
    /// The one of the state the owner is in, some of which waits for a flush.
    Now,
}

/// Whether a kept tree answers a read.
pub(crate) enum Kept<'k> {
    Tree(Ref<'k, Tree>),
    /// The state asked for was built, and breaks AccessKit's contract.
    Malformed,
    /// Nothing is kept of it: the read builds it.
    Nothing,
}

impl KeptTree {
    /// What is kept of `wanted`, with the owner in the state `now`.
    pub(crate) fn read(&self, wanted: Wanted, now: &Stamp) -> Kept<'_> {
        if wanted == Wanted::Delivered
            && let Ok(tree) = Ref::filter_map(self.delivered.borrow(), Option::as_ref)
        {
            self.read.set(true);
            return Kept::Tree(tree);
        }
        let built = Ref::filter_map(self.of_state.borrow(), |built| {
            built
                .as_ref()
                .filter(|(of, _)| of == now)
                .map(|(_, tree)| tree)
        });
        match built.map(|tree| Ref::filter_map(tree, Option::as_ref)) {
            Ok(Ok(tree)) => Kept::Tree(tree),
            Ok(Err(_)) => Kept::Malformed,
            Err(_) => Kept::Nothing,
        }
    }

    /// Keeps `tree`, built whole for `wanted` with the owner in the state `now`; `None` where the
    /// contract refused it.
    pub(crate) fn keep(&self, wanted: Wanted, now: &Stamp, tree: Option<Tree>) {
        match (wanted, tree) {
            (Wanted::Delivered, Some(tree)) => {
                self.delivered.replace(Some(tree));
            }
            (_, tree) => {
                self.of_state.replace(Some((now.clone(), tree)));
            }
        }
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn is_kept(&self) -> bool {
        self.delivered.borrow().is_some() || self.of_state.borrow().is_some()
    }

    /// Drops what is kept: the next read builds its tree.
    pub(crate) fn release(&self) {
        self.delivered.replace(None);
        self.of_state.replace(None);
    }

    /// The adapter was handed `update`, the changes since the last publication.
    pub(crate) fn publish(&mut self, update: &TreeUpdate) {
        self.settle();
        let read = self.read.take();
        let kept = self.delivered.get_mut();
        let follows = read
            && kept.as_mut().is_some_and(|tree| {
                // The consumer panics on an update that breaks its contract, as the adapter does:
                // what it left half applied is dropped.
                FirstPanic::new()
                    .contain(|| tree.update_and_process_changes(update.clone(), &mut Unheard))
                    .is_some()
            });
        if !follows {
            *kept = None;
        }
    }

    /// A flush found nothing to hand the adapter: what was built for the state before it answers no
    /// read any more.
    pub(crate) fn settle(&mut self) {
        *self.of_state.get_mut() = None;
    }

    /// The adapter was handed another tree whole, or holds none any more.
    pub(crate) fn replace(&mut self) {
        *self = Self::default();
    }
}

/// Hears none of the changes an update makes: a read asks the tree itself.
struct Unheard;

impl TreeChangeHandler for Unheard {
    fn node_added(&mut self, _: &NodeRef<'_>) {}
    fn node_updated(&mut self, _: &NodeRef<'_>, _: &NodeRef<'_>) {}
    fn focus_moved(&mut self, _: Option<&NodeRef<'_>>, _: Option<&NodeRef<'_>>) {}
    fn node_removed(&mut self, _: &NodeRef<'_>) {}
}

/// Builds the tree `update` describes whole; `None` when it breaks AccessKit's contract (a
/// duplicate child, a child with no node). The adapter would panic on the same update; a read
/// reports it instead of unwinding through the caller's owner turn.
pub(crate) fn whole(update: TreeUpdate) -> Option<Tree> {
    FirstPanic::new().contain(|| Tree::new(update, true))
}

#[cfg(test)]
mod tests {
    use accesskit::{Node, NodeId, Role, TreeId};

    use super::*;
    use crate::stamped::Stamped;

    const ROOT: NodeId = NodeId(1);
    const CHILD: NodeId = NodeId(2);
    const MISSING: NodeId = NodeId(3);

    /// The root over `children`, with a node for `CHILD` alone.
    fn root_over(children: &[NodeId]) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_children(children);
        TreeUpdate {
            nodes: vec![(ROOT, root), (CHILD, Node::new(Role::Button))],
            tree: Some(accesskit::TreeInfo::new(ROOT)),
            tree_id: TreeId::ROOT,
            focus: ROOT,
        }
    }

    #[test]
    fn an_update_that_breaks_the_contract_builds_no_tree() {
        assert!(whole(root_over(&[CHILD])).is_some());
        assert!(whole(root_over(&[CHILD, MISSING])).is_none());
    }

    #[test]
    fn a_publication_that_breaks_the_contract_drops_the_tree() {
        let mut kept = KeptTree::default();
        let tree = whole(root_over(&[CHILD])).expect("a child with its node");
        let state = Stamped::new(()).stamp();
        kept.keep(Wanted::Delivered, &state, Some(tree));
        assert!(matches!(
            kept.read(Wanted::Delivered, &state),
            Kept::Tree(_)
        ));
        let mut broken = root_over(&[CHILD, MISSING]);
        broken.tree = None;
        kept.publish(&broken);
        assert!(
            matches!(kept.read(Wanted::Delivered, &state), Kept::Nothing),
            "half applied, it is dropped"
        );
    }
}
