//! The focus of children kept mounted one of which is shown: the tabs of a
//! shell.
//!
//! The host calls [`SlotsShown::follow`] in its build, before its children are
//! updated, and puts each child in a [`SlotFocusHost`] inside whatever keeps
//! the child from the focus while it is hidden.

use std::cell::Cell;
use std::rc::Rc;

use flui_interaction::focus::{FocusManager, FocusScopeNode, TraversalEdgeBehavior};
use flui_view::BoxedView;
use flui_view::prelude::*;

use super::FocusScope;

/// What one kept child remembers of the focus. A clone is the same memory.
#[derive(Clone, Debug)]
pub struct SlotFocus(Rc<Memory>);

#[derive(Debug)]
struct Memory {
    scope: Rc<FocusScopeNode>,
    shown: Cell<bool>,
    /// Whether the focus was in the child as it was hidden.
    had_focus: Cell<bool>,
    /// How often the child was shown again to take the focus back.
    returns: Cell<usize>,
}

impl SlotFocus {
    /// The memory of a child not shown yet.
    #[must_use]
    pub fn new() -> Self {
        let scope = FocusScopeNode::with_debug_label("Slot");
        // Tab goes on to what is around the children, such as a tab bar.
        scope.set_traversal_edge_behavior(TraversalEdgeBehavior::ParentScope);
        Self(Rc::new(Memory {
            scope,
            shown: Cell::new(false),
            had_focus: Cell::new(false),
            returns: Cell::new(0),
        }))
    }

    fn has_focus(&self) -> bool {
        self.0.scope.as_focus_node().has_focus()
    }

    /// Focus what had the focus in the child last, or its first control when
    /// that is gone. A child with nothing to focus takes nothing: a focus held
    /// for a control yet to mount could be taken from elsewhere by then.
    fn take_back(&self) {
        let scope = &self.0.scope;
        let has_a_control = || {
            let controls = scope.sorted_traversal_order(None);
            controls.iter().any(|node| node.can_request_focus())
        };
        if self.remembers_a_control() || has_a_control() {
            scope.set_first_focus();
        }
    }

    /// Whether what had the focus last can take it, one Tab skips included, as a
    /// `SelectionArea` is.
    fn remembers_a_control(&self) -> bool {
        let mut last = self.0.scope.focused_child();
        while let Some(scope) = last.as_ref().and_then(|node| node.as_scope()) {
            last = scope.focused_child();
        }
        last.is_some_and(|node| node.can_request_focus())
    }
}

impl Default for SlotFocus {
    fn default() -> Self {
        Self::new()
    }
}

/// Tells the kept children of a host which of them is shown.
#[derive(Clone, Debug)]
pub struct SlotsShown(Rc<FocusManager>);

impl SlotsShown {
    /// For the host whose state `ctx` creates.
    #[must_use]
    pub fn new(ctx: &dyn LifecycleContext) -> Self {
        Self(ctx.focus_manager())
    }

    /// Note which of `slots` are shown now. One shown again takes the focus back
    /// if it had it as it was hidden, unless something outside the slots has it.
    /// A slot that leaves is one of them, not shown.
    pub fn follow<'a>(&self, slots: impl Iterator<Item = (&'a SlotFocus, bool)> + Clone) {
        let inside = slots.clone().any(|(slot, _)| slot.has_focus());
        // One unmounted by the build this runs in is settled only after it.
        let holder = self.0.primary_focus().filter(|node| node.is_attached());
        let outside = !inside && holder.is_some();
        for (slot, shown) in slots {
            let memory = &*slot.0;
            match (memory.shown.replace(shown), shown) {
                (true, false) => memory.had_focus.set(slot.has_focus()),
                (false, true) if memory.had_focus.take() && !outside => {
                    memory.returns.set(memory.returns.get().wrapping_add(1));
                }
                _ => {}
            }
        }
    }
}

/// Hosts the focus scope of a kept child, and gives it the focus back as
/// [`SlotsShown::follow`] says.
#[derive(Clone, StatefulView)]
#[view(always_rebuild)]
pub struct SlotFocusHost {
    slot: SlotFocus,
    returns: usize,
    child: BoxedView,
}

impl SlotFocusHost {
    /// `child` with the memory `slot`.
    #[must_use]
    pub fn new(slot: &SlotFocus, child: impl IntoView) -> Self {
        Self {
            slot: slot.clone(),
            returns: slot.0.returns.get(),
            child: child.into_view().boxed(),
        }
    }
}

impl std::fmt::Debug for SlotFocusHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SlotFocusHost")
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

/// Persistent state for [`SlotFocusHost`].
#[derive(Debug)]
pub struct SlotFocusHostState;

impl StatefulView for SlotFocusHost {
    type State = SlotFocusHostState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SlotFocusHostState
    }
}

impl ViewState<SlotFocusHost> for SlotFocusHostState {
    /// Runs once what is around the host lets the child have the focus again.
    fn did_update_view(&mut self, old_view: &SlotFocusHost, new_view: &SlotFocusHost) {
        if new_view.returns != old_view.returns {
            new_view.slot.take_back();
        }
    }

    fn build(&self, view: &SlotFocusHost, _ctx: &dyn BuildContext) -> impl IntoView {
        FocusScope::with_external_node(Rc::clone(&view.slot.0.scope), view.child.clone())
    }
}
