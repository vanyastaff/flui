//! A traversal policy boundary carried by a plain focus-tree node.

use super::Focus;
use flui_foundation::CreationSite;
use flui_interaction::focus::{
    FocusNode, FocusNodeRegistration, FocusTraversalPolicy, ReadingOrderPolicy,
    TraversalEdgeBehavior,
};
use flui_view::prelude::*;
use std::rc::Rc;

/// Orders descendants as one traversal block without creating a focus scope.
///
/// The default policy is the order the screen is read in. By default
/// an edge continues in the containing group or scope; other edge behaviors
/// loop inside the group, stop, or release presentation focus.
#[derive(Clone, Debug, StatefulView)]
pub struct FocusTraversalGroup {
    child: BoxedView,
    policy: Option<Rc<dyn FocusTraversalPolicy>>,
    edge: TraversalEdgeBehavior,
    #[view(site)]
    site: CreationSite,
}

impl FocusTraversalGroup {
    /// Group the child's focus nodes into one policy-ordered traversal block.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            policy: None,
            edge: TraversalEdgeBehavior::ParentScope,
            site: CreationSite::here(),
        }
    }
    /// Use a custom ordering policy for this group.
    #[must_use]
    pub fn policy(mut self, policy: Rc<dyn FocusTraversalPolicy>) -> Self {
        self.policy = Some(policy);
        self
    }
    /// Select what traversal does at this group's edge.
    #[must_use]
    pub fn edge_behavior(mut self, edge: TraversalEdgeBehavior) -> Self {
        self.edge = edge;
        self
    }
}

fn same_policy(
    a: Option<&Rc<dyn FocusTraversalPolicy>>,
    b: Option<&Rc<dyn FocusTraversalPolicy>>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// Lifecycle ownership of the group's generation-checked policy registration.
#[derive(Debug)]
pub struct FocusTraversalGroupState {
    node: Rc<FocusNode>,
    registration: Option<FocusNodeRegistration>,
    policy: Option<Rc<dyn FocusTraversalPolicy>>,
    edge: TraversalEdgeBehavior,
}

impl StatefulView for FocusTraversalGroup {
    type State = FocusTraversalGroupState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let node = FocusNode::with_debug_label("FocusTraversalGroup");
        node.set_can_request_focus(false);
        node.set_skip_traversal(true);
        FocusTraversalGroupState {
            node,
            registration: None,
            policy: self.policy.clone(),
            edge: self.edge,
        }
    }
}

impl FocusTraversalGroupState {
    fn register(&mut self) {
        let policy = self
            .policy
            .clone()
            .unwrap_or_else(|| Rc::new(ReadingOrderPolicy));
        self.registration = Some(self.node.register_traversal_group(policy, self.edge));
    }
}

impl ViewState<FocusTraversalGroup> for FocusTraversalGroupState {
    fn init_state(&mut self, _ctx: &dyn LifecycleContext) {
        self.register();
    }
    fn did_update_view(&mut self, _old: &FocusTraversalGroup, new: &FocusTraversalGroup) {
        if self.edge == new.edge && same_policy(self.policy.as_ref(), new.policy.as_ref()) {
            return;
        }
        self.edge = new.edge;
        let previous = std::mem::replace(&mut self.policy, new.policy.clone());
        self.register();
        drop(previous);
    }
    fn dispose(&mut self) {
        self.registration.take();
    }
    fn build(&self, view: &FocusTraversalGroup, _ctx: &dyn BuildContext) -> impl IntoView {
        Focus::with_external_node(Rc::clone(&self.node), view.child.clone())
            .include_semantics(false)
    }
}

#[cfg(test)]
mod tests {
    use flui_testing::heap::HeapCounts;

    use super::FocusTraversalGroup;
    use crate::SizedBox;

    #[test]
    fn default_focus_traversal_group_defers_policy_allocation_until_mount() {
        let child = SizedBox::shrink();
        let (counts, group) = HeapCounts::during(|| FocusTraversalGroup::new(child));
        assert!(group.policy.is_none());
        // Only the boxed child view allocates (`1` allocation), with zero Rc<ReadingOrderPolicy>.
        assert_eq!(counts.allocations, 1, "{counts:?}");
    }
}
