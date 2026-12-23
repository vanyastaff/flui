//! Deactivation and reactivation of subtrees.

use flui_foundation::ElementId;
use flui_foundation::panic::FirstPanic;

use super::ElementTree;
use crate::RebuildReason;

impl ElementTree {
    /// Reactivate a subtree and schedule dependency lifecycle work for every
    /// node with an inherited read, including a lookup that found no provider.
    ///
    /// A node that is still owed a build is queued for it too, unless it waits
    /// in the queue with its reasons: the queue drops the entry of an inactive
    /// element it comes to, and an element that was mounted and never built
    /// owns no render object until it is.
    pub(super) fn activate_subtree(
        &mut self,
        root: ElementId,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let Some(node) = self.get(id) else {
                continue;
            };
            let depth = node.depth();
            self.stack_owned_children(id, owner.child_manager_registry, &mut stack);

            let mut owed = None;
            if let Some(node) = self.get_mut(id) {
                node.element_mut().activate(owner);
                let element = node.element();
                owed = element.is_dirty().then(|| {
                    if element.awaits_first_build() {
                        RebuildReason::InitialMount
                    } else {
                        RebuildReason::ParentUpdate
                    }
                });
            }
            if owner.activate_inherited_dependent(id) {
                owner.note_dependency_change(id);
                owner.schedule_build_for(id, depth, RebuildReason::DependencyChange);
            } else if let Some(reason) = owed
                && !owner.dirty_reasons.contains_key(&id)
            {
                owner.schedule_build_for(id, depth, reason);
            }
        }
    }

    /// Deactivate a subtree and synchronously release every inherited edge.
    ///
    /// Provider maps are clean before this returns, so a notification later in
    /// the same frame cannot enqueue an inactive historical dependent.
    pub(super) fn deactivate_subtree(
        &mut self,
        root: ElementId,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            self.stack_owned_children(id, owner.child_manager_registry, &mut stack);
            self.deactivate_inherited_dependencies(id, owner);
            if let Some(node) = self.get_mut(id) {
                node.element_mut().deactivate(owner);
            }
        }
    }

    /// Deactivate an element (temporary removal).
    pub fn deactivate(&mut self, id: ElementId, owner: &mut crate::ElementOwner<'_>) {
        self.deactivate_subtree(id, owner);
    }

    /// Activate an element (re-insertion after deactivation).
    pub fn activate(&mut self, id: ElementId, owner: &mut crate::ElementOwner<'_>) {
        let mut caught = FirstPanic::new();
        caught.contain(|| self.activate_subtree(id, owner));
        if caught.is_held() {
            // Public activation has no substituting caller to consume the
            // handoff. Clear it before resuming so a caught unwind cannot
            // suppress an unrelated later recovery on this owner.
            owner.take_staged_lifecycle_panic();
            caught.resume();
        }
    }
}
