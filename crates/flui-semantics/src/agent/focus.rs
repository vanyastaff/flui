//! Where the window's keyboard focus is (`element.type_text`, `element.press_keys`): what an act
//! that types asks before it sends a key or a text, which go to whatever holds the focus and not to
//! where the act aimed.
//!
//! The focus is the node that takes the keys, so a field that points at an active descendant (a
//! combobox's option) is the focused one, not the option. A root that only stands in for a window
//! with nothing focused holds none.

use accesskit::{NodeId, TreeId};
use accesskit_consumer::{NodeRef, TreeState};
use flui_protocol::{act::FocusPlace, tree::ElementId, wire::ActionName};

use super::{NoTreeReason, WireReadError, element_id, wire_node};
use crate::owner::SemanticsOwner;

/// Where the keyboard focus stands against one element, from one committed tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FocusReading {
    /// Where the focus is.
    pub place: FocusPlace,
    /// The node that holds the focus, `None` with it on nothing the tree shows.
    pub focused: Option<ElementId>,
    /// Whether the element offers the focus action.
    pub offers_focus: bool,
}

impl FocusReading {
    /// The focused node, when it is on one line with the element.
    #[must_use]
    pub fn on_line(self) -> Option<ElementId> {
        self.focused.filter(|_| self.place.is_on_line())
    }
}

impl SemanticsOwner {
    /// Where the keyboard focus stands against `element`.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly, [`WireReadError::NotFound`] when the
    /// tree does not hold `element`, [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn focus_against(&self, element: ElementId) -> Result<FocusReading, WireReadError> {
        self.with_published(|state, root_claims_focus| {
            let node = state
                .node_by_tree_local_id(NodeId(element.as_u64()), TreeId::ROOT)
                .ok_or(WireReadError::NotFound { element })?;
            let focused = focused_node(state, root_claims_focus);
            let place = match focused {
                Some(focused) if focused.is_descendant_of(&node) => FocusPlace::Within,
                Some(focused) if node.is_descendant_of(&focused) => FocusPlace::Around,
                _ => FocusPlace::Elsewhere,
            };
            let offers_focus = wire_node(&node, element, root_claims_focus)
                .actions
                .contains(&ActionName::Focus);
            Ok(FocusReading {
                place,
                focused: focused.and_then(|focused| element_id(&focused)),
                offers_focus,
            })
        })
        .map_err(unread)?
    }

    /// The node that holds the keyboard focus, `None` with it on nothing the tree shows.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly, [`WireReadError::Malformed`] when the
    /// published tree breaks AccessKit's contract.
    pub fn focused_element(&self) -> Result<Option<ElementId>, WireReadError> {
        self.with_published(|state, root_claims_focus| {
            focused_node(state, root_claims_focus).and_then(|focused| element_id(&focused))
        })
        .map_err(unread)
    }
}

fn focused_node(state: &TreeState, root_claims_focus: bool) -> Option<NodeRef<'_>> {
    Some(state.focus_in_tree()).filter(|focused| !focused.is_root() || root_claims_focus)
}

fn unread(no_tree_reason: NoTreeReason) -> WireReadError {
    match no_tree_reason {
        NoTreeReason::NoTree => WireReadError::NoTree,
        NoTreeReason::Malformed => WireReadError::Malformed,
    }
}
