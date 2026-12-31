//! Keyboard focus: the focus tree, its owner and traversal.
//!
//! - [`FocusManager`] - Keyboard focus management for one presentation
//! - [`FocusScopeNode`] - Groups focusable elements for keyboard navigation
//! - [`FocusTraversalPolicy`] - Determines Tab/Shift+Tab navigation order
//!
//! [`FocusManager`] owns keyboard dispatch for the presentation.

pub(crate) mod focus_scope;
mod key_ledger;
mod manager;
mod traversal;

pub use focus_scope::{
    EntryTarget, FocusAttachment, FocusCause, FocusDetachOutcome, FocusNode,
    FocusNodeChangeCallback, FocusNodeRegistration, FocusPosition, FocusRequestOutcome,
    FocusScopeNode, FocusTraversalPolicy, FocusTreeError, KeyCancelHandler, KeyEventHandler,
    KeyEventResult, NodeContext, ReadingOrderPolicy, RectOnly, ResolvedStep, TraversalDirection,
    TraversalEdgeBehavior, TraversalEntry,
};
pub(crate) use key_ledger::is_modifier;
pub use manager::{
    FocusChangeCallback, FocusManager, GlobalKeyRegistration, GlobalKeyRegistrationError,
};
pub use traversal::{FocusDirection, FocusTraversalOverrides};
