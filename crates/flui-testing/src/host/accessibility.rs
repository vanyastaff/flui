//! The accessibility bridge a headless host plays for each window.

#[cfg(doc)]
use super::HeadlessHost;

use std::cell::{Cell, RefCell};

use flui_semantics::platform::{
    AccessibilityActionListener, AccessibilityActivationListener, AssistiveFocusListener,
    PlatformAccessibility,
};
use rustc_hash::FxHashSet;

/// The accessibility bridge of a [`HeadlessHost`]'s window: assistive
/// technology attaches when a test asks, published updates are folded into
/// the tree an adapter would hold, and the action listener the UI runtime
/// registers is handed to a test that plays the adapter.
#[derive(Default)]
pub(super) struct HeadlessAccessibility {
    active: Cell<bool>,
    activation: RefCell<Option<AccessibilityActivationListener>>,
    pub(super) action: RefCell<Option<AccessibilityActionListener>>,
    pub(super) assistive_focus: RefCell<Option<AssistiveFocusListener>>,
    pub(super) published: RefCell<Option<accesskit::TreeUpdate>>,
}

impl HeadlessAccessibility {
    /// Attach assistive technology: the listener the UI runtime registered flips
    /// the presentation's semantics flag, which the next frame reconciles
    /// onto the pipeline.
    pub(super) fn attach(&self) {
        self.active.set(true);
        let listener = self.activation.borrow().clone();
        if let Some(listener) = listener {
            listener(true);
        }
    }
}

impl HeadlessAccessibility {
    /// Detach assistive technology: the listener clears the presentation's
    /// semantics flag, and the next frame stops collecting unless an agent
    /// still holds the tree.
    pub(super) fn detach(&self) {
        self.active.set(false);
        let listener = self.activation.borrow().clone();
        if let Some(listener) = listener {
            listener(false);
        }
    }
}

impl PlatformAccessibility for HeadlessAccessibility {
    /// Fold `update` into the published tree as an adapter does: an update
    /// carrying tree data replaces it, any other replaces the nodes it names,
    /// adds the rest, and drops those no longer reachable from the root, which only an update that
    /// lists other children can leave.
    fn publish(&self, update: accesskit::TreeUpdate) {
        let mut published = self.published.borrow_mut();
        match published.as_mut() {
            Some(tree) if update.tree.is_none() => {
                let mut reshaped = false;
                for (id, node) in update.nodes {
                    match tree.nodes.iter_mut().find(|(known, _)| *known == id) {
                        Some(slot) => {
                            reshaped |= slot.1.children() != node.children();
                            slot.1 = node;
                        }
                        None => tree.nodes.push((id, node)),
                    }
                }
                tree.focus = update.focus;
                // An adapter drops the nodes no longer reachable from the
                // root, so the kept tree tracks the live one instead of
                // accumulating every node ever published.
                if reshaped && let Some(root) = tree.tree.as_ref().map(|data| data.root) {
                    let mut reachable = FxHashSet::<accesskit::NodeId>::from_iter([root]);
                    let mut pending = vec![root];
                    while let Some(id) = pending.pop() {
                        if let Some((_, node)) = tree.nodes.iter().find(|(known, _)| *known == id) {
                            for &child in node.children() {
                                if reachable.insert(child) {
                                    pending.push(child);
                                }
                            }
                        }
                    }
                    tree.nodes.retain(|(id, _)| reachable.contains(id));
                }
            }
            _ => *published = Some(update),
        }
    }

    fn is_active(&self) -> bool {
        self.active.get()
    }

    fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
        let displaced = self.activation.borrow_mut().replace(listener);
        let _caught = flui_foundation::panic::catch(|| drop(displaced));
    }

    fn set_action_listener(&self, listener: AccessibilityActionListener) {
        let displaced = self.action.borrow_mut().replace(listener);
        let _caught = flui_foundation::panic::catch(|| drop(displaced));
    }

    /// A test plays the screen reader, so the cursor is reported: through
    /// [`HeadlessHost::move_assistive_focus`].
    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        flui_semantics::platform::AssistiveFocusSupport::Reported
    }

    fn set_assistive_focus_listener(&self, listener: AssistiveFocusListener) {
        let displaced = self.assistive_focus.borrow_mut().replace(listener);
        let _caught = flui_foundation::panic::catch(|| drop(displaced));
    }
}
