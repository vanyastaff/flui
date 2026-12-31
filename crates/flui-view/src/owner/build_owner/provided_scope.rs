//! Who reads what an element publishes, as the build owner answers it: the
//! readers of its source in the reactive graph's ledger (ADR-0549 §3).

use flui_foundation::ElementId;

use super::BuildOwner;

impl BuildOwner {
    /// The elements that read a value `provider` publishes, in the order they
    /// first did: the readers of the source the element owns.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn inherited_dependents(&self, provider: ElementId) -> Vec<ElementId> {
        self.reactive.published_readers(provider)
    }

    /// After `id`'s build: if it published another set of types than the one
    /// its node's scope names (ADR-0322 §5), re-derive the scope there and
    /// down the subtree, and wake every descendant that looked a provider up,
    /// found or not, since the provider it resolves may have moved. A first
    /// build publishes before any child exists, so that one touches one node.
    pub(super) fn refresh_provided_scope(
        &mut self,
        tree: &mut crate::tree::ElementTree,
        id: ElementId,
    ) {
        let scope_stale = tree
            .get_mut(id)
            .is_some_and(|node| node.element_mut().take_provided_scope_stale());
        if !scope_stale {
            return;
        }
        for (descendant, depth) in tree.refresh_provided_scope(id, &self.child_manager_registry) {
            if self.reactive.looks_up_a_provider(descendant) {
                self.pending_dependency_changes.insert(descendant);
                self.schedule_build_for(descendant, depth, crate::RebuildReason::DependencyChange);
            }
        }
    }
}
