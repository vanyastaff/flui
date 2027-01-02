//! Owner-affine focus tree and traversal primitives.
//!
//! Focus nodes form a tree parallel to the view tree. A node is created
//! unbound, then acquires the exact [`crate::focus::FocusManager`] owner when its
//! subtree is attached below that manager's root scope. There is no ambient
//! focus manager and no registry keyed by node IDs.

use flui_foundation::ShortSort as _;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
};

use super::traversal::{FocusTraversalOverrides, GroupConfig, GroupOrderCache, GroupOrderSnapshot};
use flui_foundation::geometry::Rect;
use flui_foundation::panic::RecoveryScope;
use flui_foundation::{AtomicIdMint, ChangeNotifier, ReadingPlace};
use flui_platform::input::keyboard::KeyEvent;
use smallvec::SmallVec;
use thiserror::Error;

use super::manager::FocusClosePanic;
use crate::close::{CloseMode, CloseTombstone};
use crate::focus::FocusManager;

use crate::ids::FocusNodeId;

static NEXT_FOCUS_NODE_ID: AtomicIdMint<FocusNodeId> = AtomicIdMint::new();

fn allocate_focus_node_id(mint: &AtomicIdMint<FocusNodeId>) -> FocusNodeId {
    mint.next()
        .expect("BUG: a process creates fewer than 2^64 - 1 focus nodes")
}

/// Owner-local callback for handling key events.
pub type KeyEventHandler = Rc<dyn Fn(&KeyEvent) -> KeyEventResult>;

/// Owner-local callback told that a key whose press a node's path took has
/// ended without its release reaching that path: focus moved to another
/// traversal unit while the key was held, or the window lost activation. It
/// receives that key-down. Nothing is handled or activated through it; a
/// node that began something on the press (a keyboard scroll) ends it here.
pub type KeyCancelHandler = Rc<dyn Fn(&KeyEvent)>;

/// Where a node is, asked on demand.
///
/// Arrow keys and the reveal on focus read the rectangle, Tab the reading place.
pub trait FocusPosition {
    /// The bounding rectangle, in root coordinates. `None` while the node is not laid out.
    fn rect(&self) -> Option<Rect<f64>>;

    /// Where the node stands in the order the screen is read, which Tab follows. `None` while the
    /// node is not in the tree: Tab then comes to it after every node that has a place.
    fn reading_place(&self) -> Option<ReadingPlace>;
}

/// The position of a node that is drawn and stands nowhere in the reading order: a rectangle, asked
/// of the closure, and no place. Tab comes to such a node after every one that has a place.
#[derive(Debug, Clone, Copy)]
#[expect(clippy::exhaustive_structs, reason = "a name for the closure it holds")]
pub struct RectOnly<F>(pub F);

impl<F: Fn() -> Option<Rect<f64>>> FocusPosition for RectOnly<F> {
    fn rect(&self) -> Option<Rect<f64>> {
        (self.0)()
    }

    fn reading_place(&self) -> Option<ReadingPlace> {
        None
    }
}

/// What the widget layer records about where a node sits in its tree. This
/// crate cannot hold an element reference itself because it sits below the
/// element tree.
///
/// Opaque here: this crate stores and returns it and never reads it.
/// `flui-widgets` records the `Actions` chain visible at the node's `Focus`
/// widget, so a `Shortcuts` above the focused widget resolves an intent from
/// the focused widget's position.
pub type NodeContext = Rc<dyn std::any::Any>;

/// ChangeNotifier-style callback for one focus node.
pub type FocusNodeChangeCallback = Rc<dyn Fn()>;

/// Result of one focus-node key handler.
///
/// These three outcomes form the closed propagation algebra: continue, consume,
/// or stop without consuming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
#[expect(
    clippy::exhaustive_enums,
    reason = "the propagation algebra is continue, consume, or stop without consuming"
)]
pub enum KeyEventResult {
    /// Stop propagation and consume the event.
    Handled,
    /// Continue to the parent focus node.
    Ignored,
    /// Stop propagation without consuming the event.
    SkipRemainingHandlers,
}

impl KeyEventResult {
    /// Whether native default handling should be prevented.
    #[must_use]
    pub const fn is_handled(self) -> bool {
        matches!(self, Self::Handled)
    }

    /// Combine several handler channels on one node.
    pub fn combine(self, other: Self) -> Self {
        use KeyEventResult::{Handled, Ignored, SkipRemainingHandlers};
        match (self, other) {
            (Handled, _) | (_, Handled) => Handled,
            (SkipRemainingHandlers, _) | (_, SkipRemainingHandlers) => SkipRemainingHandlers,
            (Ignored, Ignored) => Ignored,
        }
    }
}

/// A structural focus-tree mutation failed.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FocusTreeError {
    /// The mutation would create a parent cycle.
    #[error(
        "focus node {child:?} cannot be attached below {parent:?}: the edge would create a cycle"
    )]
    Cycle {
        /// Proposed parent.
        parent: FocusNodeId,
        /// Proposed child.
        child: FocusNodeId,
    },
    /// A live node is already attached and must be reparented explicitly.
    #[error("focus node {node:?} is already attached below {parent:?}")]
    AlreadyAttached {
        /// Attached node.
        node: FocusNodeId,
        /// Current parent.
        parent: FocusNodeId,
    },
    /// Parent and child belong to different focus managers.
    #[error("focus subtree rooted at {node:?} belongs to a different FocusManager")]
    ManagerMismatch {
        /// Root of the mismatched subtree.
        node: FocusNodeId,
    },
    /// The manager was closed and its nodes are permanently retired.
    #[error("focus node {node:?} belongs to a closed FocusManager")]
    OwnerClosed {
        /// Retired node.
        node: FocusNodeId,
    },
    /// An attachment was superseded by a later attach or reparent operation.
    #[error("focus attachment for node {node:?} is stale")]
    StaleAttachment {
        /// Node whose generation no longer matches.
        node: FocusNodeId,
    },
    /// A replacement node is already bound or attached to a focus tree.
    #[error("replacement focus node {replacement:?} is already attached or manager-bound")]
    ReplacementAttached {
        /// Replacement that is unavailable for a fresh attachment.
        replacement: FocusNodeId,
    },
    /// A replacement node already owns children.
    #[error("replacement focus node {replacement:?} must not have children")]
    ReplacementNotEmpty {
        /// Replacement whose existing subtree would make ownership ambiguous.
        replacement: FocusNodeId,
    },
    /// Ordinary nodes and scope backing nodes cannot replace each other.
    #[error(
        "focus node {current:?} and replacement {replacement:?} have incompatible concrete kinds"
    )]
    ReplacementKindMismatch {
        /// Currently attached node.
        current: FocusNodeId,
        /// Proposed replacement.
        replacement: FocusNodeId,
    },
    /// A focus-change notification is being published; replacing a node now
    /// would publish its edge ahead of that notification. Nothing was changed.
    #[error("focus node {node:?} cannot be replaced while a focus change is being published")]
    NotificationInFlight {
        /// Node whose replacement was refused.
        node: FocusNodeId,
    },
}

/// Why a focus transition happened.
///
/// The cause decides the presentation's input modality: a transition caused
/// by keyboard traversal or by assistive technology makes focus visible
/// ([`FocusNode::has_visible_focus`]); a programmatic one or a press leaves the modality
/// as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FocusCause {
    /// Application or framework code asked for focus.
    Programmatic,
    /// A press on the node's own control: what takes the focus is under the pointer, so nothing moves
    /// to show it.
    Press,
    /// Keyboard traversal (Tab, arrows, a list's own navigation keys).
    Traversal,
    /// Keyboard traversal that goes back (Shift+Tab, the arrows up and left): it comes to a node
    /// from its end, which matters to one whose parts take the focus by themselves, as a view of
    /// the system does.
    TraversalBack,
    /// Assistive technology moved focus (UI Automation `SetFocus`, an
    /// accessibility focus action).
    Assistive,
}

impl FocusCause {
    /// The keyboard went through the page, either way.
    #[must_use]
    pub const fn is_traversal(self) -> bool {
        matches!(self, Self::Traversal | Self::TraversalBack)
    }

    /// What a step `direction` through the page causes.
    const fn of_a_step(direction: TraversalDirection) -> Self {
        match direction {
            TraversalDirection::Forward => Self::Traversal,
            TraversalDirection::Backward => Self::TraversalBack,
        }
    }
}

/// Where Tab entering a traversal unit puts the focus ([`TraversalEntry`]).
#[non_exhaustive]
pub enum EntryTarget {
    /// Focus this node: the unit itself or one of its descendants.
    Node(Rc<FocusNode>),
    /// The target is known but not built yet: focus stays on the unit, whose
    /// owner moves it when the target mounts.
    Pending,
    /// Focus the unit itself (an empty list).
    Unit,
}

impl std::fmt::Debug for EntryTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Node(node) => f.debug_tuple("Node").field(&node.id()).finish(),
            Self::Pending => f.write_str("Pending"),
            Self::Unit => f.write_str("Unit"),
        }
    }
}

/// Decides where traversal entering a unit lands
/// ([`FocusNode::register_traversal_entry`]).
pub type TraversalEntry = Rc<dyn Fn() -> EntryTarget>;

/// Returns a traversal unit's logical child focus nodes in logical order
/// (such as a lazy list's rows by index, rather than focus-tree attachment
/// order).
pub type OrderedChildren = Rc<dyn Fn() -> Vec<Rc<FocusNode>>>;

/// Result of a node-level focus request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use]
pub enum FocusRequestOutcome {
    /// Accepted — applied immediately, or, when requested from inside a
    /// focus-change listener, queued and applied after the in-flight
    /// notification completes (see `FocusManager`'s notification-ordering
    /// contract). Does not by itself mean the node has primary focus yet:
    /// for a queued request, `has_primary_focus()` only becomes true once
    /// the notification that queued it finishes.
    Focused,
    /// The node is detached; the request will be fulfilled when it attaches.
    Queued,
    /// The node or one of its ancestors currently refuses focus.
    Rejected,
    /// The node belongs to a manager that has been closed.
    OwnerClosed,
    /// The widget that created this node has let it go (detached it on
    /// dispose, or replaced it); the request is dropped, nothing waits for a
    /// later attachment. An application's own node detached with its host
    /// stays [`Self::Queued`] instead.
    Stale,
}

/// Result of detaching through a [`FocusAttachment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
#[must_use]
pub enum FocusDetachOutcome {
    /// The live attachment was detached.
    Detached,
    /// The handle no longer describes the node's current attachment.
    Stale,
    /// The owner closed and retired the node.
    OwnerClosed,
}

#[derive(Debug, Clone)]
enum ManagerBinding {
    Unbound,
    Bound(Weak<FocusManager>),
    Closed(CloseTombstone),
}

/// What a move of a node below a parent still owes once the tree is
/// committed and the caller recorded the node's new attachment generation:
/// the listeners of the nodes whose [`FocusNode::can_request_focus`] the move
/// flipped, and the first-focus requests the move may fulfil. Both run user
/// code, so they run last, in one recovery round.
#[must_use = "a move owes its listeners and its first-focus requests"]
struct PendingAdoption {
    node: Rc<FocusNode>,
    parent: Rc<FocusNode>,
    /// Whether the old ancestors let descendant focus reach the node; `None`
    /// when the node stayed under the same parent.
    reached: Option<bool>,
    /// Whether the node or one of its descendants has the primary focus, which got other ancestors.
    focused: bool,
}

impl PendingAdoption {
    fn settle(self) {
        let Self {
            node,
            parent,
            reached,
            focused,
        } = self;
        let flipped = reached.is_some_and(|reached| {
            reached
                != node
                    .ancestors()
                    .all(|ancestor| ancestor.allows_descendant_focus())
        });
        let mut round = flui_foundation::panic::PanicRecovery::new();
        let mut recovery = round.scope();
        if focused {
            recovery.run(|| {
                if let Some(manager) = node.manager() {
                    manager.primary_moved_in_tree();
                }
            });
        }
        if flipped {
            if node.own_can_request_focus() {
                node.notify_listeners_in_round(&mut recovery);
            }
            if node.allows_descendant_focus() {
                node.notify_eligible_descendants(&mut recovery);
            }
        }
        FocusNode::fulfill_pending_first_focus_subtree(&node, &mut recovery);
        parent.fulfill_pending_first_focus_ancestors(&mut recovery);
        round.retire(node);
        round.retire(parent);
        round.finish();
    }
}

/// Generation-checked ownership of one focus-tree attachment.
///
/// The handle is intentionally not `Clone`: a widget owns one current
/// attachment. Reparenting updates this handle's generation; any older handle
/// is unable to detach the new mount.
pub struct FocusAttachment {
    node: Weak<FocusNode>,
    node_id: FocusNodeId,
    generation: Cell<u64>,
}

impl std::fmt::Debug for FocusAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusAttachment")
            .field("node", &self.node.upgrade().map(|node| node.id()))
            .field("node_id", &self.node_id)
            .field("generation", &self.generation.get())
            .finish()
    }
}

impl FocusAttachment {
    fn current(node: &Rc<FocusNode>) -> Self {
        Self {
            node: Rc::downgrade(node),
            node_id: node.id(),
            generation: Cell::new(node.attachment_generation.get()),
        }
    }

    /// Whether this handle still describes a live attachment.
    #[must_use]
    pub fn is_attached(&self) -> bool {
        let Some(node) = self.node.upgrade() else {
            return false;
        };
        node.is_attached() && node.attachment_generation.get() == self.generation.get()
    }

    /// Move the attached subtree below `parent` without dropping focus.
    pub fn reparent(&self, parent: &Rc<FocusNode>) -> Result<(), FocusTreeError> {
        let Some(node) = self.node.upgrade() else {
            return Err(FocusTreeError::StaleAttachment { node: self.node_id });
        };
        self.ensure_current(&node)?;
        let (attachment, adopted) = parent.adopt_node_internal(&node)?;
        self.generation.set(attachment.generation.get());
        if let Some(adopted) = adopted {
            adopted.settle();
        }
        Ok(())
    }

    /// Atomically replace the node owned by this attachment.
    ///
    /// The replacement takes the current node's exact parent slot and child
    /// subtree. Descendant attachments remain current because their nodes are
    /// neither detached nor assigned a new attachment generation. The current
    /// node is retired from this tree and this handle becomes stale; the
    /// returned handle exclusively owns the replacement attachment.
    ///
    /// `replacement` must be an empty, unbound node of the same concrete kind
    /// (ordinary node or focus-scope backing node) as the current node.
    ///
    /// A replacement requested while a focus change is being published (from
    /// a focus listener) is refused with
    /// [`FocusTreeError::NotificationInFlight`] before anything changes: its
    /// own edge would otherwise be published ahead of the one in flight.
    pub fn replace_node(
        &self,
        replacement: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        let (attachment, settlement) =
            self.replace_node_unsettled(replacement, FocusNodeFlags::default())?;
        settlement.settle();
        Ok(attachment)
    }

    pub(crate) fn replace_node_unsettled(
        &self,
        replacement: &Rc<FocusNode>,
        flags: FocusNodeFlags,
    ) -> Result<(FocusAttachment, FocusReplaceSettlement), FocusTreeError> {
        let Some(current) = self.node.upgrade() else {
            return Err(FocusTreeError::StaleAttachment { node: self.node_id });
        };
        self.ensure_current(&current)?;
        if current
            .manager()
            .is_some_and(|manager| manager.is_notification_in_flight())
        {
            return Err(FocusTreeError::NotificationInFlight { node: current.id() });
        }
        FocusNode::replace_attached_node_unsettled(&current, replacement, flags)
    }

    /// Detach the current subtree. Repeated or superseded calls are inert.
    ///
    /// Detaching a node its widget created ends that node's life: a later
    /// request on it answers [`FocusRequestOutcome::Stale`]. That holds also
    /// when an ancestor's removal already unbound it, but not when a newer
    /// attachment has mounted it again.
    pub fn detach(&self) -> FocusDetachOutcome {
        let Some(node) = self.node.upgrade() else {
            return FocusDetachOutcome::Stale;
        };
        if matches!(*node.manager_binding.borrow(), ManagerBinding::Closed(_)) {
            return FocusDetachOutcome::OwnerClosed;
        }
        if node.manager().is_some_and(|manager| manager.is_closed()) {
            return FocusDetachOutcome::OwnerClosed;
        }
        if node.attachment_generation.get() != self.generation.get() || !node.is_attached() {
            if !node.is_attached() {
                node.retire_if_widget_owned();
            }
            return FocusDetachOutcome::Stale;
        }
        let Some(parent) = node.parent() else {
            return FocusDetachOutcome::Stale;
        };
        parent.remove_child(&node);
        node.retire_if_widget_owned();
        FocusDetachOutcome::Detached
    }

    fn ensure_current(&self, node: &FocusNode) -> Result<(), FocusTreeError> {
        if matches!(*node.manager_binding.borrow(), ManagerBinding::Closed(_)) {
            return Err(FocusTreeError::OwnerClosed { node: node.id() });
        }
        if node.manager().is_some_and(|manager| manager.is_closed()) {
            return Err(FocusTreeError::OwnerClosed { node: node.id() });
        }
        if node.attachment_generation.get() != self.generation.get() || !node.is_attached() {
            return Err(FocusTreeError::StaleAttachment { node: node.id() });
        }
        Ok(())
    }
}

/// Structural flags applied atomically to a [`FocusNode`] once an unsettled
/// attach or replacement passes validation, before any user focus listener
/// runs.
#[derive(Clone, Copy, Default, Debug)]
pub struct FocusNodeFlags {
    /// Initial `can_request_focus` flag when overriding the node's current value.
    pub can_request_focus: Option<bool>,
    /// Initial `skip_traversal` flag when overriding the node's current value.
    pub skip_traversal: Option<bool>,
    /// Initial `descendants_are_focusable` flag when overriding the node's current value.
    pub descendants_are_focusable: Option<bool>,
    /// Initial scope `traversal_edge_behavior` when overriding a [`FocusScopeNode`].
    pub traversal_edge_behavior: Option<TraversalEdgeBehavior>,
}

/// Deferred focus fulfillment owed after
/// [`crate::__runtime::attach_focus_node_unsettled`] committed structural
/// ownership without running user focus listeners.
#[must_use = "call settle() after storing the attachment and installing registrations"]
pub struct FocusAttachSettlement {
    parent: Rc<FocusNode>,
    child: Rc<FocusNode>,
    has_manager: bool,
}

impl std::fmt::Debug for FocusAttachSettlement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusAttachSettlement")
            .field("parent", &self.parent.id())
            .field("child", &self.child.id())
            .finish_non_exhaustive()
    }
}

impl FocusAttachSettlement {
    /// Fulfill pending focus requests and scope first-focus intents unlocked
    /// by the committed structural attachment.
    pub fn settle(self) {
        let mut round = flui_foundation::panic::PanicRecovery::new();
        let mut recovery = round.scope();
        if self.has_manager {
            FocusNode::fulfill_pending_subtree(&self.child, &mut recovery);
        }
        FocusNode::fulfill_pending_first_focus_subtree(&self.child, &mut recovery);
        self.parent
            .fulfill_pending_first_focus_ancestors(&mut recovery);
        round.finish();
    }
}

/// Deferred focus notifications and fulfillment owed after
/// [`crate::__runtime::replace_focus_node_unsettled`] committed structural
/// ownership without running user focus listeners.
#[must_use = "store ownership state, call settle(), then update registrations"]
pub struct FocusReplaceSettlement {
    manager: Rc<FocusManager>,
    replacement: Rc<FocusNode>,
    replacement_generation: u64,
    previous_primary: Option<Rc<FocusNode>>,
    eligibility_changed: bool,
}

impl std::fmt::Debug for FocusReplaceSettlement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusReplaceSettlement")
            .field("replacement", &self.replacement.id())
            .field("replacement_generation", &self.replacement_generation)
            .finish_non_exhaustive()
    }
}

impl FocusReplaceSettlement {
    /// Publish focus-change notifications for the replaced node and fulfill
    /// pending focus intents on the replacement subtree.
    pub fn settle(self) {
        let mut round = flui_foundation::panic::PanicRecovery::new();
        let mut recovery = round.scope();
        if let Some(previous_primary) = self.previous_primary {
            recovery.run(|| {
                self.manager.finish_node_replacement(previous_primary);
            });
        }

        if self.replacement.is_attached()
            && self.replacement.attachment_generation.get() == self.replacement_generation
        {
            if self.eligibility_changed
                && self
                    .replacement
                    .ancestors()
                    .all(|ancestor| ancestor.allows_descendant_focus())
            {
                self.replacement.notify_eligible_descendants(&mut recovery);
            }
            FocusNode::fulfill_pending_subtree(&self.replacement, &mut recovery);
            FocusNode::fulfill_pending_first_focus_subtree(&self.replacement, &mut recovery);
            self.replacement
                .fulfill_pending_first_focus_ancestors(&mut recovery);
        }
        round.finish();
    }
}

/// A node property that registrations install: the value, and the generation
/// of the write that installed it, so a registration dropped after a later
/// write leaves that write's value alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusNodeRegistrationKind {
    KeyHandler,
    KeyCancelHandler,
    Position,
    Context,
    TraversalGroup,
    TraversalOverrides,
    TraversalEntry,
    OrderedChildren,
}

/// Generation-checked ownership of one replaceable [`FocusNode`] property.
///
/// A registration is returned by
/// [`FocusNode::register_on_key_event`], [`FocusNode::register_on_key_cancel`],
/// [`FocusNode::register_position`], [`FocusNode::register_context`],
/// [`FocusNode::register_traversal_group`] or [`FocusNode::register_traversal_overrides`].
/// Dropping it clears the installed
/// value only when no later writer has replaced that property. This lets a
/// widget clean up the callback it installed without erasing newer
/// caller-owned state on a hosted external node.
///
/// Registrations are intentionally neither cloneable nor reusable: exactly
/// one token owns each installed generation.
#[must_use = "dropping the registration immediately removes the installed focus-node property"]
pub struct FocusNodeRegistration {
    node: Weak<FocusNode>,
    generation: u64,
    kind: FocusNodeRegistrationKind,
    armed: bool,
}

impl FocusNodeRegistration {
    fn new(node: &Rc<FocusNode>, generation: u64, kind: FocusNodeRegistrationKind) -> Self {
        Self {
            node: Rc::downgrade(node),
            generation,
            kind,
            armed: true,
        }
    }

    /// Whether this token still owns the currently installed property value.
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.armed
            && self.node.upgrade().is_some_and(|node| {
                !node.is_closed()
                    && match self.kind {
                        FocusNodeRegistrationKind::KeyHandler => node
                            .rare
                            .get()
                            .is_some_and(|rare| rare.on_key_event.is_current(self.generation)),
                        FocusNodeRegistrationKind::KeyCancelHandler => node
                            .rare
                            .get()
                            .is_some_and(|rare| rare.on_key_cancel.is_current(self.generation)),
                        FocusNodeRegistrationKind::Position => {
                            node.position.is_current(self.generation)
                        }
                        FocusNodeRegistrationKind::Context => {
                            node.context.is_current(self.generation)
                        }
                        FocusNodeRegistrationKind::TraversalGroup => node
                            .rare
                            .get()
                            .is_some_and(|rare| rare.traversal_group.is_current(self.generation)),
                        FocusNodeRegistrationKind::TraversalOverrides => {
                            node.rare.get().is_some_and(|rare| {
                                rare.traversal_overrides_generation.get() == self.generation
                            })
                        }
                        FocusNodeRegistrationKind::TraversalEntry => node
                            .rare
                            .get()
                            .is_some_and(|rare| rare.traversal_entry.is_current(self.generation)),
                        FocusNodeRegistrationKind::OrderedChildren => node
                            .rare
                            .get()
                            .is_some_and(|rare| rare.ordered_children.is_current(self.generation)),
                    }
            })
    }

    /// Transfer the installed value to the node's external owner.
    ///
    /// The property remains installed, but dropping this token will no longer
    /// clear it. This is used when a hosted node changes from widget-managed
    /// configuration to source-of-truth external configuration.
    pub fn relinquish(mut self) {
        self.armed = false;
    }

    fn clear_if_current(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let Some(node) = self.node.upgrade() else {
            return;
        };
        match self.kind {
            FocusNodeRegistrationKind::KeyHandler => {
                if let Some(rare) = node.rare.get() {
                    rare.on_key_event.clear(self.generation, &node);
                }
            }
            FocusNodeRegistrationKind::KeyCancelHandler => {
                if let Some(rare) = node.rare.get() {
                    rare.on_key_cancel.clear(self.generation, &node);
                }
            }
            FocusNodeRegistrationKind::Position => {
                node.position.clear(self.generation, &node);
            }
            FocusNodeRegistrationKind::Context => {
                node.context.clear(self.generation, &node);
            }
            FocusNodeRegistrationKind::TraversalGroup => {
                if let Some(rare) = node.rare.get() {
                    rare.traversal_group.clear(self.generation, &node);
                }
            }
            FocusNodeRegistrationKind::TraversalOverrides => {
                if let Some(rare) = node.rare.get()
                    && rare.traversal_overrides_generation.get() == self.generation
                {
                    *rare.traversal_overrides.borrow_mut() = FocusTraversalOverrides::default();
                }
            }
            FocusNodeRegistrationKind::TraversalEntry => {
                if let Some(rare) = node.rare.get() {
                    rare.traversal_entry.clear(self.generation, &node);
                }
            }
            FocusNodeRegistrationKind::OrderedChildren => {
                if let Some(rare) = node.rare.get() {
                    rare.ordered_children.clear(self.generation, &node);
                }
            }
        }
    }
}

impl Drop for FocusNodeRegistration {
    fn drop(&mut self) {
        self.clear_if_current();
    }
}

impl std::fmt::Debug for FocusNodeRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusNodeRegistration")
            .field("node_id", &self.node.upgrade().map(|node| node.id()))
            .field("generation", &self.generation)
            .field("kind", &self.kind)
            .field("current", &self.is_current())
            .finish_non_exhaustive()
    }
}
/// What few focus nodes register. A node makes room for these with the
/// first registration of one and keeps it: a registration's generation
/// lives here, and outlives the value it names. A control's node (a button,
/// a checkbox) registers none of them; a node with a key handler (a
/// scrollable, a text field, `Shortcuts`) pays this box.
struct RareRegistrations {
    on_key_event: RegisteredValue<KeyEventHandler>,
    on_key_cancel: RegisteredValue<KeyCancelHandler>,
    traversal_entry: RegisteredValue<TraversalEntry>,
    ordered_children: RegisteredValue<OrderedChildren>,
    traversal_group: RegisteredValue<GroupConfig>,
    traversal_overrides: RefCell<FocusTraversalOverrides>,
    traversal_overrides_generation: Cell<u64>,
    /// The stored fallback geometry of [`FocusNode::set_rect`]. A node a
    /// widget hosts measures through its position and never stores one.
    rect: Cell<Rect<f64>>,
}

impl RareRegistrations {
    fn new() -> Self {
        Self {
            on_key_event: RegisteredValue::new(),
            on_key_cancel: RegisteredValue::new(),
            traversal_entry: RegisteredValue::new(),
            ordered_children: RegisteredValue::new(),
            traversal_group: RegisteredValue::new(),
            traversal_overrides: RefCell::new(FocusTraversalOverrides::default()),
            traversal_overrides_generation: Cell::new(0),
            rect: Cell::new(Rect::ZERO),
        }
    }
}

/// A node in the owner-local focus tree.
pub struct FocusNode {
    id: FocusNodeId,
    debug_label: Option<Cow<'static, str>>,
    parent: RefCell<Option<Weak<FocusNode>>>,
    children: RefCell<Vec<Rc<FocusNode>>>,
    can_request_focus: Cell<bool>,
    skip_traversal: Cell<bool>,
    descendants_are_focusable: Cell<bool>,
    scope_owner: Option<Weak<FocusScopeNode>>,
    listeners: ChangeNotifier,
    position: RegisteredValue<Rc<dyn FocusPosition>>,
    context: RegisteredValue<NodeContext>,
    manager_binding: RefCell<ManagerBinding>,
    attached: Cell<bool>,
    /// The cause of a request made while unbound, fulfilled on attachment.
    pending_focus_request: Cell<Option<FocusCause>>,
    /// The node was created by a widget for itself (`__runtime::mark_widget_owned`).
    widget_owned: Cell<bool>,
    /// A widget-owned node its widget let go: requests answer `Stale`.
    retired: Cell<bool>,
    attachment_generation: Cell<u64>,
    rare: OnceCell<Box<RareRegistrations>>,
}

/// A node property that registrations install: the value, and the generation
/// of the write that installed it, so a registration dropped after a later
/// write leaves that write's value alone.
struct RegisteredValue<T> {
    value: RefCell<Option<T>>,
    generation: Cell<u64>,
}

impl<T> RegisteredValue<T> {
    const fn new() -> Self {
        Self {
            value: RefCell::new(None),
            generation: Cell::new(0),
        }
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.get() == generation
    }

    /// Take the value, for a closing node.
    fn take(&self) -> Option<T> {
        self.value.borrow_mut().take()
    }
}

impl<T: Clone> RegisteredValue<T> {
    /// The installed value, cloned out of the borrow so the code it runs may
    /// replace it.
    fn get(&self) -> Option<T> {
        self.value.borrow().clone()
    }
}

impl<T> RegisteredValue<T> {
    /// Write `value` (`None` clears) and return the write's generation. The
    /// value it replaces is retired with no borrow held; on a closed `node`,
    /// `value` itself is.
    fn write(&self, value: Option<T>, node: &FocusNode) -> u64 {
        let generation = self
            .generation
            .get()
            .checked_add(1)
            .expect("BUG: focus-node property generation exhausted");
        self.generation.set(generation);
        let mut failure = FocusClosePanic::for_rejection(node.close_mode());
        if node.is_closed() {
            failure.retire(value);
        } else {
            let previous = std::mem::replace(&mut *self.value.borrow_mut(), value);
            failure.retire(previous);
        }
        failure.finish();
        generation
    }

    /// Write a generation-owned registration value. If retiring the displaced
    /// value will unwind before the caller receives its
    /// [`FocusNodeRegistration`], clear and retire the newly installed value
    /// too so an unowned registration is never left on `node`.
    fn write_registered(&self, value: T, node: &FocusNode) -> u64 {
        let generation = self
            .generation
            .get()
            .checked_add(1)
            .expect("BUG: focus-node property generation exhausted");
        self.generation.set(generation);
        let mut failure = FocusClosePanic::for_rejection(node.close_mode());
        if node.is_closed() {
            failure.retire(value);
        } else {
            let previous = self.value.borrow_mut().replace(value);
            failure.retire(previous);
            if failure.will_unwind() && self.is_current(generation) {
                let installed = self.take();
                failure.retire(installed);
            }
        }
        failure.finish();
        generation
    }

    /// Clear the value the write `generation` installed, unless a later write
    /// replaced it.
    fn clear(&self, generation: u64, node: &FocusNode) {
        if !self.is_current(generation) {
            return;
        }
        let previous = self.take();
        let mut failure = FocusClosePanic::for_rejection(node.close_mode());
        failure.retire(previous);
        failure.finish();
    }
}

pub(super) struct ClosedFocusNode {
    node: Rc<FocusNode>,
    key_handler: Option<KeyEventHandler>,
    key_cancel: Option<KeyCancelHandler>,
    position: Option<Rc<dyn FocusPosition>>,
    context: Option<NodeContext>,
    policy: Option<Rc<dyn FocusTraversalPolicy>>,
    group_policy: Option<Rc<dyn FocusTraversalPolicy>>,
    entry: Option<TraversalEntry>,
    ordered_children: Option<OrderedChildren>,
}

impl ClosedFocusNode {
    pub(super) fn retire(self, recovery: &mut RecoveryScope<'_>) {
        let Self {
            node,
            key_handler,
            key_cancel,
            position,
            context,
            policy,
            group_policy,
            entry,
            ordered_children,
        } = self;
        // The order a healthy close always kept: key handlers, listeners,
        // position, context. The listeners retire through the channel's
        // dispose, which closes the ledger with the node.
        recovery.retire(key_handler);
        recovery.retire(key_cancel);
        let listeners = node.listeners.dispose_and_take_listeners();
        for listener in listeners {
            recovery.retire(listener);
        }
        recovery.retire(position);
        recovery.retire(context);
        recovery.retire(policy);
        recovery.retire(group_policy);
        recovery.retire(entry);
        recovery.retire(ordered_children);
        recovery.retire(node);
    }
}

impl FocusNode {
    /// Create an unattached focus node.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Self::create(None, None)
    }

    /// Create an unattached focus node with a diagnostics label.
    #[must_use]
    pub fn with_debug_label(label: impl Into<Cow<'static, str>>) -> Rc<Self> {
        Self::create(Some(label.into()), None)
    }

    fn create(
        label: Option<Cow<'static, str>>,
        scope_owner: Option<Weak<FocusScopeNode>>,
    ) -> Rc<Self> {
        Self::create_with_mint(label, scope_owner, &NEXT_FOCUS_NODE_ID)
    }

    fn create_with_mint(
        label: Option<Cow<'static, str>>,
        scope_owner: Option<Weak<FocusScopeNode>>,
        mint: &AtomicIdMint<FocusNodeId>,
    ) -> Rc<Self> {
        Rc::new(Self {
            id: allocate_focus_node_id(mint),
            debug_label: label,
            parent: RefCell::new(None),
            children: RefCell::new(Vec::new()),
            can_request_focus: Cell::new(true),
            skip_traversal: Cell::new(false),
            descendants_are_focusable: Cell::new(true),
            scope_owner,
            listeners: ChangeNotifier::new(),
            position: RegisteredValue::new(),
            context: RegisteredValue::new(),
            manager_binding: RefCell::new(ManagerBinding::Unbound),
            attached: Cell::new(false),
            pending_focus_request: Cell::new(None),
            widget_owned: Cell::new(false),
            retired: Cell::new(false),
            attachment_generation: Cell::new(1),
            rare: OnceCell::new(),
        })
    }

    fn new_scope_backing_node(
        label: Option<Cow<'static, str>>,
        scope_owner: Weak<FocusScopeNode>,
    ) -> Rc<Self> {
        Self::create(label, Some(scope_owner))
    }

    /// Stable diagnostics identity for this node.
    #[inline]
    pub fn id(&self) -> FocusNodeId {
        self.id
    }

    /// Optional diagnostics label.
    #[inline]
    pub fn debug_label(&self) -> Option<&str> {
        self.debug_label.as_deref()
    }

    /// Whether this node and its ancestors currently allow a focus request.
    #[inline]
    pub fn can_request_focus(&self) -> bool {
        self.own_can_request_focus()
            && self
                .ancestors()
                .all(|ancestor| ancestor.allows_descendant_focus())
    }

    /// Change this node's focus eligibility.
    pub fn set_can_request_focus(&self, can_request_focus: bool) {
        let allowed = self.allows_descendant_focus();
        if self.can_request_focus.replace(can_request_focus) == can_request_focus {
            return;
        }
        let should_unfocus = !can_request_focus
            && (self.has_primary_focus() || (self.is_scope() && self.has_focus()));
        self.notify_eligibility_change(
            allowed != self.allows_descendant_focus(),
            |recovery| {
                if should_unfocus {
                    recovery.run(|| {
                        if let Some(manager) = self.manager() {
                            manager.unfocus();
                        }
                    });
                }
            },
            |recovery| {
                if can_request_focus {
                    if self.is_scope() {
                        for child in self.children() {
                            Self::fulfill_pending_first_focus_subtree(&child, recovery);
                            recovery.retire(child);
                        }
                    }
                    self.fulfill_pending_first_focus_ancestors(recovery);
                }
            },
        );
    }

    /// Whether traversal skips this node.
    #[inline]
    pub fn skip_traversal(&self) -> bool {
        self.skip_traversal.get()
    }

    /// Change whether traversal skips this node.
    pub fn set_skip_traversal(&self, skip: bool) {
        if self.skip_traversal.replace(skip) != skip {
            if self.is_closed() {
                self.notify_listeners();
                return;
            }
            let mut round = flui_foundation::panic::PanicRecovery::new();
            let mut recovery = round.scope();
            self.notify_listeners_in_round(&mut recovery);
            if !skip {
                self.fulfill_pending_first_focus_ancestors(&mut recovery);
            }
            round.finish();
        }
    }

    /// Whether descendants may receive focus.
    #[inline]
    pub fn descendants_are_focusable(&self) -> bool {
        self.descendants_are_focusable.get()
    }

    /// Change descendant focus eligibility.
    pub fn set_descendants_are_focusable(&self, focusable: bool) {
        let allowed = self.allows_descendant_focus();
        if self.descendants_are_focusable.replace(focusable) == focusable {
            return;
        }
        let should_unfocus = !focusable && self.has_focus() && !self.has_primary_focus();
        self.notify_eligibility_change(
            allowed != self.allows_descendant_focus(),
            |recovery| {
                if should_unfocus {
                    recovery.run(|| {
                        if let Some(manager) = self.manager() {
                            manager.unfocus();
                        }
                    });
                }
            },
            |recovery| {
                if focusable {
                    for child in self.children() {
                        Self::fulfill_pending_first_focus_subtree(&child, recovery);
                        recovery.retire(child);
                    }
                    self.fulfill_pending_first_focus_ancestors(recovery);
                }
            },
        );
    }

    /// Whether the node currently belongs to a live manager tree.
    #[inline]
    pub fn is_attached(&self) -> bool {
        self.attached.get()
    }

    /// Current parent, if any.
    pub fn parent(&self) -> Option<Rc<FocusNode>> {
        self.parent.borrow().as_ref().and_then(Weak::upgrade)
    }

    /// The children as they are now, in the order they were attached: a child attached or removed
    /// while they are gone through changes nothing of it. Up to four are listed without an
    /// allocation, as most nodes have.
    pub fn children(
        &self,
    ) -> impl DoubleEndedIterator<Item = Rc<FocusNode>> + ExactSizeIterator + use<> {
        SmallVec::<[_; 4]>::from_iter(self.children.borrow().iter().cloned()).into_iter()
    }

    /// Pushes live children in reverse attachment order directly onto `stack` without
    /// constructing or spilling a temporary `SmallVec`.
    #[inline]
    pub(super) fn push_children_rev(&self, stack: &mut Vec<Rc<FocusNode>>) {
        let children = self.children.borrow();
        stack.extend(children.iter().rev().cloned());
    }

    /// Current traversal geometry.
    ///
    /// Providers may replace themselves reentrantly. Snapshot retirement runs
    /// outside the provider borrow and preserves the first provider failure.
    pub fn rect(&self) -> Rect<f64> {
        let provider = self.position.get();
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        let rect = provider.as_ref().and_then(|provider| {
            if failure.preserving() {
                None
            } else {
                failure.invoke(|| provider.rect()).flatten()
            }
        });
        failure.retire(provider);
        failure.finish();
        rect.unwrap_or_else(|| self.stored_rect())
    }

    /// Where the node stands in the order the screen is read, `None` while nothing places it.
    ///
    /// The provider runs under the same terms as in [`rect`](Self::rect).
    #[must_use]
    pub fn reading_place(&self) -> Option<ReadingPlace> {
        let provider = self.position.get();
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        let place = provider.as_ref().and_then(|provider| {
            if failure.preserving() {
                None
            } else {
                failure.invoke(|| provider.reading_place()).flatten()
            }
        });
        failure.retire(provider);
        failure.finish();
        place
    }

    /// Store the rectangle of a node that has no [`FocusPosition`], or whose position answers none.
    /// Arrow keys and the reveal on focus read it; Tab goes by the reading place and does not.
    pub fn set_rect(&self, rect: Rect<f64>) {
        self.rare().rect.set(rect);
    }

    /// Install what answers where the node is: its rectangle for arrow keys and its reading place
    /// for Tab.
    pub fn set_position(&self, provider: Rc<dyn FocusPosition>) {
        self.position.write(Some(provider), self);
    }

    /// Remove what answers where the node is. The node then has the stored rectangle and no reading
    /// place.
    pub fn clear_position(&self) {
        self.position.write(None, self);
    }

    /// Install what answers where the node is, as [`set_position`](Self::set_position), with
    /// generation-checked
    /// cleanup ownership.
    ///
    /// Dropping the returned registration clears `provider` only if no later
    /// writer has replaced the node's position.
    pub fn register_position(
        self: &Rc<Self>,
        provider: Rc<dyn FocusPosition>,
    ) -> FocusNodeRegistration {
        let generation = self.position.write_registered(provider, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::Position)
    }

    /// What the widget layer recorded about this node's position, if
    /// anything ([`NodeContext`]).
    #[must_use]
    pub fn context(&self) -> Option<NodeContext> {
        self.context.get()
    }

    /// Record the widget layer's [`NodeContext`] with generation-checked
    /// cleanup ownership.
    ///
    /// Dropping the returned registration clears `context` only if no later
    /// writer has replaced it.
    pub fn register_context(self: &Rc<Self>, context: NodeContext) -> FocusNodeRegistration {
        let generation = self.context.write_registered(context, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::Context)
    }

    /// Install this node's key handler.
    pub fn set_on_key_event(&self, handler: KeyEventHandler) {
        self.rare().on_key_event.write(Some(handler), self);
    }

    /// Clear this node's key handler.
    pub fn clear_on_key_event(&self) {
        // A node that never had a key handler has nothing to clear, and no
        // registration of one whose generation a write would retire.
        if let Some(rare) = self.rare.get() {
            rare.on_key_event.write(None, self);
        }
    }

    /// Install this node's key handler with generation-checked cleanup
    /// ownership.
    ///
    /// Dropping the returned registration clears `handler` only if no later
    /// writer has replaced the node's key-handler slot.
    pub fn register_on_key_event(
        self: &Rc<Self>,
        handler: KeyEventHandler,
    ) -> FocusNodeRegistration {
        let generation = self.rare().on_key_event.write_registered(handler, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::KeyHandler)
    }

    /// Install this node's [`KeyCancelHandler`] with generation-checked
    /// cleanup ownership.
    ///
    /// Every node on the path that heard a cancelled key's press is told, the
    /// pressed node first, whatever its key handler answered then. Dropping
    /// the returned registration clears `handler` only if no later writer has
    /// replaced it.
    pub fn register_on_key_cancel(
        self: &Rc<Self>,
        handler: KeyCancelHandler,
    ) -> FocusNodeRegistration {
        let generation = self.rare().on_key_cancel.write_registered(handler, self);
        FocusNodeRegistration::new(
            self,
            generation,
            FocusNodeRegistrationKind::KeyCancelHandler,
        )
    }

    /// The rarely used registrations, made on first use.
    fn rare(&self) -> &RareRegistrations {
        self.rare.get_or_init(|| Box::new(RareRegistrations::new()))
    }

    /// The fallback geometry [`set_rect`](Self::set_rect) stored, or the
    /// empty rectangle of a node that never stored one.
    fn stored_rect(&self) -> Rect<f64> {
        self.rare.get().map_or(Rect::ZERO, |rare| rare.rect.get())
    }

    fn next_property_generation(generation: &Cell<u64>) -> u64 {
        let next = generation
            .get()
            .checked_add(1)
            .expect("BUG: focus-node property generation exhausted");
        generation.set(next);
        next
    }

    /// Install weak linear traversal links with generation-checked cleanup.
    pub fn register_traversal_overrides(
        self: &Rc<Self>,
        overrides: FocusTraversalOverrides,
    ) -> FocusNodeRegistration {
        let rare = self.rare();
        let generation = Self::next_property_generation(&rare.traversal_overrides_generation);
        if !self.is_closed() {
            *rare.traversal_overrides.borrow_mut() = overrides;
        }
        FocusNodeRegistration::new(
            self,
            generation,
            FocusNodeRegistrationKind::TraversalOverrides,
        )
    }

    /// Establish a policy boundary without introducing a focus scope or history.
    pub fn register_traversal_group(
        self: &Rc<Self>,
        policy: Rc<dyn FocusTraversalPolicy>,
        edge: TraversalEdgeBehavior,
    ) -> FocusNodeRegistration {
        let group = GroupConfig { policy, edge };
        let generation = self.rare().traversal_group.write_registered(group, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::TraversalGroup)
    }

    pub(super) fn attachment_generation(&self) -> u64 {
        self.attachment_generation.get()
    }

    pub(super) fn traversal_group_snapshot(&self) -> Option<GroupConfig> {
        self.rare.get()?.traversal_group.get()
    }
    pub(super) fn traversal_group_edge(&self) -> Option<TraversalEdgeBehavior> {
        self.rare
            .get()?
            .traversal_group
            .value
            .borrow()
            .as_ref()
            .map(|group| group.edge)
    }
    pub(super) fn traversal_override_target(
        &self,
        direction: TraversalDirection,
    ) -> Option<Rc<FocusNode>> {
        self.rare
            .get()?
            .traversal_overrides
            .borrow()
            .target(direction)
    }
    pub(super) fn traversal_close_mode(&self) -> CloseMode {
        self.close_mode()
    }
    pub(super) fn traversal_geometry_snapshot(&self) -> (Option<Rc<dyn FocusPosition>>, Rect<f64>) {
        (self.position.get(), self.stored_rect())
    }

    /// Register a listener for focus or focusability changes on this node.
    ///
    /// The listeners are the notification channel: delivery snapshots the
    /// channel's membership, skips a listener withdrawn earlier in the same
    /// dispatch, and contains a panicking listener in the notifying round.
    /// A closed node refuses the admission before the channel sees it.
    pub(super) fn listen(&self, listener: impl Fn() + 'static) -> flui_foundation::Subscription {
        if self.is_closed() {
            let mut failure = FocusClosePanic::for_rejection(self.close_mode());
            failure.retire(listener);
            failure.finish();
            return flui_foundation::Subscription::inert();
        }
        self.listeners.listen(Rc::new(listener))
    }

    /// Subscribe to focus or focusability changes until the subscription is dropped.
    /// A change of [`can_request_focus`](Self::can_request_focus) that an ancestor's flag
    /// or a move under another parent makes is delivered too.
    pub fn subscribe(&self, listener: impl Fn() + 'static) -> flui_foundation::Subscription {
        self.listen(listener)
    }

    /// Deliver this node's listener round on its notification channel. The
    /// callers pass the recovery scope of the round that owns them: the
    /// manager's transition round, or this method's own for the
    /// property-change notifies.
    pub(crate) fn notify_listeners(&self) {
        if self.is_closed() {
            let failure = FocusClosePanic::for_rejection(self.close_mode());
            failure.finish();
            return;
        }
        let mut round = flui_foundation::panic::PanicRecovery::new();
        self.notify_listeners_in_round(&mut round.scope());
        round.finish();
    }

    /// Run `before` (any unfocus required by revoking eligibility), deliver
    /// the listeners of this node and any affected descendants, and then run
    /// `after` (the first-focus requests the change may fulfil), all in one
    /// recovery round: a panic in any phase costs neither later listeners nor
    /// later phases their call, and the first failure is resumed once all have
    /// run. When `descendants` is set (whether this node lets its descendants
    /// take focus flipped) and the ancestors above this node let it reach
    /// them, the descendants whose [`can_request_focus`](Self::can_request_focus)
    /// flipped with it hear it too (see
    /// [`notify_eligible_descendants`](Self::notify_eligible_descendants)).
    fn notify_eligibility_change(
        &self,
        descendants: bool,
        before: impl FnOnce(&mut flui_foundation::panic::RecoveryScope<'_>),
        after: impl FnOnce(&mut flui_foundation::panic::RecoveryScope<'_>),
    ) {
        if self.is_closed() {
            self.notify_listeners();
            return;
        }
        let mut round = flui_foundation::panic::PanicRecovery::new();
        let mut recovery = round.scope();
        before(&mut recovery);
        self.notify_listeners_in_round(&mut recovery);
        if descendants
            && self
                .ancestors()
                .all(|ancestor| ancestor.allows_descendant_focus())
        {
            self.notify_eligible_descendants(&mut recovery);
        }
        after(&mut recovery);
        round.finish();
    }

    /// Deliver, inside `recovery`, the listeners of each descendant whose
    /// [`can_request_focus`](Self::can_request_focus) follows whether this
    /// node's descendants can reach focus: each one with its own flag set and
    /// no node between it and this one closed to descendant focus. A
    /// listener (a `Focus` widget's rebuild) reads the effective eligibility,
    /// which an ancestor changes without the descendant's own state changing.
    /// Each node's children are read when the walk reaches it, so a listener
    /// that moves or detaches a node is followed: a detached node hears
    /// nothing.
    fn notify_eligible_descendants(
        &self,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        let mut stack = Vec::new();
        self.push_children_rev(&mut stack);
        while let Some(node) = stack.pop() {
            if node.own_can_request_focus() {
                node.notify_listeners_in_round(recovery);
            }
            if node.allows_descendant_focus() {
                node.push_children_rev(&mut stack);
            }
            recovery.retire(node);
        }
    }

    /// Deliver this node's listeners inside `recovery` — the round the
    /// manager's transition owns. The node's channel snapshots its own
    /// membership, so a listener removed earlier in the same dispatch is
    /// never called.
    pub(super) fn notify_listeners_in_round(
        &self,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        if self.parent.borrow().is_none() {
            return;
        }
        self.notify_tree_change_in_round(recovery);
    }

    /// [`notify_listeners_in_round`](Self::notify_listeners_in_round), a node without a parent
    /// included. What a listener does to the manager after another one failed, on this node or on
    /// one told before it in the round, preserves that failure.
    pub(super) fn notify_tree_change_in_round(
        &self,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        let manager = self.manager();
        {
            let latch = manager
                .as_deref()
                .map(|manager| manager.notification_failure_scope(recovery.has_failure()));
            self.listeners
                .notify_listeners_with_recovery_watched(recovery, &|recovery| {
                    if let Some(latch) = &latch {
                        latch.preserve(recovery.has_failure());
                    }
                });
        }
        recovery.retire(manager);
    }

    /// Deliver this node's listeners inside the manager's close, on the
    /// close round's recovery scope: the channel snapshots its membership
    /// and delivers, the round's own first-failure rule keeps the custody,
    /// and the close retires what the channel's `dispose` hands back. The
    /// first failure turns the close preserving for the listeners after it.
    pub(super) fn notify_close_listeners(
        &self,
        tombstone: &CloseTombstone,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        self.listeners
            .notify_listeners_with_recovery_watched(recovery, &|recovery| {
                if recovery.has_failure() {
                    tombstone.preserve();
                }
            });
    }

    fn close_mode(&self) -> CloseMode {
        match &*self.manager_binding.borrow() {
            ManagerBinding::Closed(tombstone) => tombstone.mode(),
            ManagerBinding::Bound(owner) => owner.upgrade().map_or(CloseMode::Ordinary, |owner| {
                owner.notification_failure_mode()
            }),
            ManagerBinding::Unbound => CloseMode::Ordinary,
        }
    }

    fn is_closed(&self) -> bool {
        matches!(*self.manager_binding.borrow(), ManagerBinding::Closed(_))
    }

    /// Whether this node or one of its descendants has primary focus.
    pub fn has_focus(&self) -> bool {
        if !self.is_attached() {
            return false;
        }
        let Some(manager) = self.manager() else {
            return false;
        };
        let Some(primary) = manager.primary_focus() else {
            return false;
        };
        self.id == primary.id() || self.has_descendant_node(&primary)
    }

    /// Whether this exact node has primary focus.
    pub fn has_primary_focus(&self) -> bool {
        if !self.is_attached() {
            return false;
        }
        self.manager()
            .and_then(|manager| manager.primary_focus())
            .is_some_and(|primary| primary.id() == self.id)
    }

    /// Nearest enclosing focus scope.
    pub fn enclosing_scope(&self) -> Option<Rc<FocusScopeNode>> {
        let mut current = self.parent();
        while let Some(node) = current {
            if let Some(scope) = node.as_scope() {
                return Some(scope);
            }
            current = node.parent();
        }
        None
    }

    /// This node's scope owner when it is a scope backing node.
    pub fn as_scope(&self) -> Option<Rc<FocusScopeNode>> {
        self.scope_owner.as_ref().and_then(Weak::upgrade)
    }

    /// Whether this node backs a [`FocusScopeNode`].
    pub fn is_scope(&self) -> bool {
        self.scope_owner
            .as_ref()
            .is_some_and(|owner| owner.strong_count() > 0)
    }

    /// Request focus, queueing the request while detached.
    ///
    /// A request accepted while attached is either applied immediately or,
    /// when made from inside a focus-change listener, queued and applied
    /// after the in-flight notification completes (see `FocusManager`'s
    /// notification-ordering contract) — both return
    /// [`FocusRequestOutcome::Focused`].
    pub fn request_focus(self: &Rc<Self>) -> FocusRequestOutcome {
        self.request_focus_with(FocusCause::Programmatic)
    }

    /// [`Self::request_focus`], naming why focus moves: traversal and
    /// assistive technology make focus visible
    /// ([`Self::has_visible_focus`]), a programmatic request keeps the
    /// current input modality.
    pub fn request_focus_with(self: &Rc<Self>, cause: FocusCause) -> FocusRequestOutcome {
        if self.retired.get() {
            return FocusRequestOutcome::Stale;
        }
        if !self.can_request_focus() {
            return FocusRequestOutcome::Rejected;
        }
        // Clone the binding out of the `RefCell` before acting on it: the
        // `Bound` arm below calls into the manager, which can (through a
        // reentrant focus listener) close this same manager and tombstone
        // this very node — a nested `manager_binding.borrow_mut()` while
        // this match's scrutinee borrow were still held would panic.
        let binding = self.manager_binding.borrow().clone();
        match binding {
            ManagerBinding::Unbound => {
                self.pending_focus_request.set(Some(cause));
                FocusRequestOutcome::Queued
            }
            ManagerBinding::Closed(_) => FocusRequestOutcome::OwnerClosed,
            ManagerBinding::Bound(manager) => {
                let Some(manager) = manager.upgrade() else {
                    return FocusRequestOutcome::OwnerClosed;
                };
                if manager.is_closed() {
                    return FocusRequestOutcome::OwnerClosed;
                }
                if manager.request_focus(self, cause) {
                    FocusRequestOutcome::Focused
                } else {
                    FocusRequestOutcome::Rejected
                }
            }
        }
    }

    /// Release focus when this node is primary.
    pub fn unfocus(&self) {
        if self.has_primary_focus()
            && let Some(manager) = self.manager()
        {
            manager.unfocus();
        }
    }

    /// What brought the primary focus to this node, while it has it.
    #[must_use]
    pub fn focus_cause(&self) -> Option<FocusCause> {
        let manager = self.manager()?;
        self.has_primary_focus().then(|| manager.primary_cause())
    }

    /// Whether this node has primary focus and the presentation is in
    /// keyboard modality: the last focus move came from traversal or
    /// assistive technology, or a key was pressed since the last pointer
    /// press. A focus indicator follows this, not [`Self::has_primary_focus`].
    pub fn has_visible_focus(&self) -> bool {
        self.has_primary_focus()
            && self
                .manager()
                .is_some_and(|manager| manager.is_keyboard_modality())
    }

    /// Make this node a traversal unit: its descendants stop being Tab
    /// candidates, Tab from inside it continues after the unit, scope focus
    /// history records the unit, and traversal entering the unit lands where
    /// `entry` says ([`EntryTarget`]). A lazy list is the unit; its built
    /// rows are its descendants.
    ///
    /// `ListView::focusable` registers one on its list node (`flui-widgets`,
    /// `scroll/list_focus.rs`); an application that wants one stop for a
    /// container of its own registers the entry on its own node.
    ///
    /// Dropping the returned registration removes `entry` unless a later
    /// registration replaced it.
    pub fn register_traversal_entry(
        self: &Rc<Self>,
        entry: TraversalEntry,
    ) -> FocusNodeRegistration {
        let generation = self.rare().traversal_entry.write_registered(entry, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::TraversalEntry)
    }

    pub(crate) fn register_ordered_children(
        self: &Rc<Self>,
        children: OrderedChildren,
    ) -> FocusNodeRegistration {
        let generation = self
            .rare()
            .ordered_children
            .write_registered(children, self);
        FocusNodeRegistration::new(self, generation, FocusNodeRegistrationKind::OrderedChildren)
    }

    pub(crate) fn ordered_children(&self) -> Option<Vec<Rc<FocusNode>>> {
        let callback = self.rare.get()?.ordered_children.get()?;
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        let rows = if failure.preserving() {
            None
        } else {
            failure.invoke(|| callback())
        };
        failure.retire(callback);
        failure.finish_with(rows)
    }

    pub(super) fn is_traversal_unit(&self) -> bool {
        self.rare
            .get()
            .is_some_and(|rare| rare.traversal_entry.value.borrow().is_some())
    }

    /// The outermost traversal unit containing this node (itself included)
    /// below its enclosing scope, or this node when there is none.
    pub(crate) fn traversal_unit(self: &Rc<Self>) -> Rc<FocusNode> {
        let mut unit = Rc::clone(self);
        for ancestor in self.ancestors() {
            if ancestor.is_scope() {
                break;
            }
            if ancestor.is_traversal_unit() {
                unit = ancestor;
            }
        }
        unit
    }

    /// Where focus entering this node lands: the target its traversal entry
    /// names when it is this node or a descendant that can take focus,
    /// otherwise this node. The entry is user code: it runs with no borrow
    /// held, and a panic in it lands on this node before propagating.
    pub(crate) fn entry_target(self: &Rc<Self>, failure: &mut FocusClosePanic) -> Rc<FocusNode> {
        let entry = self.rare.get().and_then(|rare| rare.traversal_entry.get());
        let Some(entry) = entry else {
            return Rc::clone(self);
        };
        let target = if failure.preserving() {
            None
        } else {
            failure.invoke(|| entry())
        };
        failure.retire(entry);
        match target {
            Some(EntryTarget::Node(node))
                if (Rc::ptr_eq(&node, self) || self.has_descendant_node(&node))
                    && node.can_request_focus() =>
            {
                node
            }
            other => {
                failure.retire(other.and_then(|target| match target {
                    EntryTarget::Node(node) => Some(node),
                    EntryTarget::Pending | EntryTarget::Unit => None,
                }));
                Rc::clone(self)
            }
        }
    }

    /// Mark a node its widget created for itself, so that its widget letting
    /// it go makes later requests [`FocusRequestOutcome::Stale`].
    pub(crate) fn mark_widget_owned(&self) {
        self.widget_owned.set(true);
    }

    fn retire_if_widget_owned(&self) {
        if self.widget_owned.get() {
            self.retired.set(true);
            self.pending_focus_request.set(None);
        }
    }

    /// Move to the next focusable node in the enclosing scope.
    pub fn next_focus(self: &Rc<Self>) -> bool {
        self.enclosing_scope()
            .is_some_and(|scope| scope.focus_next_in_scope(self))
    }

    /// Move to the previous focusable node in the enclosing scope.
    pub fn previous_focus(self: &Rc<Self>) -> bool {
        self.enclosing_scope()
            .is_some_and(|scope| scope.focus_previous_in_scope(self))
    }

    /// Invoke this node's key handler.
    pub fn handle_key_event(&self, event: &KeyEvent) -> KeyEventResult {
        let handler = self.rare.get().and_then(|rare| rare.on_key_event.get());
        let Some(handler) = handler else {
            return KeyEventResult::Ignored;
        };
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        let result = failure
            .invoke(|| handler(event))
            .unwrap_or(KeyEventResult::Ignored);
        failure.retire(handler);
        failure.finish();
        result
    }

    /// Tell this node's [`KeyCancelHandler`] that the key `press` took was
    /// cancelled. A panic propagates after the handler is retired.
    pub(super) fn handle_key_cancel(&self, press: &KeyEvent) {
        let handler = self.rare.get().and_then(|rare| rare.on_key_cancel.get());
        let Some(handler) = handler else {
            return;
        };
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        failure.run(|| handler(press));
        failure.retire(handler);
        failure.finish();
    }

    /// Iterate parent-first over ancestors.
    pub fn ancestors(&self) -> impl Iterator<Item = Rc<FocusNode>> {
        AncestorIterator {
            current: self.parent(),
        }
    }

    /// Iterate depth-first over descendants in sibling attachment order.
    pub fn descendants(&self) -> impl Iterator<Item = Rc<FocusNode>> {
        let mut stack = Vec::new();
        self.push_children_rev(&mut stack);
        DescendantIterator { stack }
    }

    /// Depth in the focus tree.
    pub fn depth(&self) -> usize {
        self.ancestors().count()
    }

    /// Attach an unbound subtree below this node.
    pub fn attach_node(
        self: &Rc<Self>,
        child: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        self.attach_child(child)
    }

    /// Move a live subtree below this node without dropping primary focus.
    pub fn adopt_node(
        self: &Rc<Self>,
        node: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        let (attachment, adopted) = self.adopt_node_internal(node)?;
        if let Some(adopted) = adopted {
            adopted.settle();
        }
        Ok(attachment)
    }

    pub(crate) fn manager(&self) -> Option<Rc<FocusManager>> {
        match &*self.manager_binding.borrow() {
            ManagerBinding::Bound(manager) => manager.upgrade(),
            ManagerBinding::Unbound | ManagerBinding::Closed(_) => None,
        }
    }

    fn has_descendant_node(&self, needle: &Rc<FocusNode>) -> bool {
        self.children
            .borrow()
            .iter()
            .any(|child| Rc::ptr_eq(child, needle) || child.has_descendant_node(needle))
    }

    fn has_descendant_id(&self, id: FocusNodeId) -> bool {
        self.children
            .borrow()
            .iter()
            .any(|child| child.id == id || child.has_descendant_id(id))
    }

    pub(crate) fn attach_node_unsettled(
        self: &Rc<Self>,
        child: &Rc<FocusNode>,
        flags: FocusNodeFlags,
    ) -> Result<(FocusAttachment, FocusAttachSettlement), FocusTreeError> {
        self.attach_child_unsettled(child, flags)
    }

    fn apply_flags_unsettled(&self, flags: FocusNodeFlags) {
        if let Some(can_request_focus) = flags.can_request_focus {
            self.can_request_focus.set(can_request_focus);
        }
        if let Some(skip_traversal) = flags.skip_traversal {
            self.skip_traversal.set(skip_traversal);
        }
        if let Some(descendants_are_focusable) = flags.descendants_are_focusable {
            self.descendants_are_focusable
                .set(descendants_are_focusable);
        }
        if let Some(edge) = flags.traversal_edge_behavior
            && let Some(scope) = self.as_scope()
        {
            scope.set_traversal_edge_behavior(edge);
        }
    }

    fn attach_child(
        self: &Rc<Self>,
        child: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        let (attachment, settlement) =
            self.attach_child_unsettled(child, FocusNodeFlags::default())?;
        settlement.settle();
        Ok(attachment)
    }

    fn attach_child_unsettled(
        self: &Rc<Self>,
        child: &Rc<FocusNode>,
        flags: FocusNodeFlags,
    ) -> Result<(FocusAttachment, FocusAttachSettlement), FocusTreeError> {
        self.validate_edge(child)?;
        let expected_manager = self.expected_manager()?;
        Self::validate_subtree_owner(child, expected_manager.as_ref())?;
        if let Some(parent) = child.parent() {
            if Rc::ptr_eq(&parent, self) {
                return Err(FocusTreeError::AlreadyAttached {
                    node: child.id(),
                    parent: self.id(),
                });
            }
            return Err(FocusTreeError::AlreadyAttached {
                node: child.id(),
                parent: parent.id(),
            });
        }

        child.apply_flags_unsettled(flags);
        *child.parent.borrow_mut() = Some(Rc::downgrade(self));
        self.children.borrow_mut().push(Rc::clone(child));

        if let Some(manager) = expected_manager.as_ref() {
            Self::bind_subtree(child, manager);
        }
        // Bump generation and snapshot the attachment before any user focus
        // listener runs, so reentrant adoption invalidates this handle instead
        // of aliasing or overwriting the new owner's generation.
        child.bump_attachment_generation();
        let attachment = FocusAttachment::current(child);

        Ok((
            attachment,
            FocusAttachSettlement {
                parent: Rc::clone(self),
                child: Rc::clone(child),
                has_manager: expected_manager.is_some(),
            },
        ))
    }

    fn replace_attached_node_unsettled(
        current: &Rc<FocusNode>,
        replacement: &Rc<FocusNode>,
        flags: FocusNodeFlags,
    ) -> Result<(FocusAttachment, FocusReplaceSettlement), FocusTreeError> {
        match &*replacement.manager_binding.borrow() {
            ManagerBinding::Unbound
                if !replacement.is_attached() && replacement.parent().is_none() => {}
            ManagerBinding::Unbound | ManagerBinding::Bound(_) => {
                return Err(FocusTreeError::ReplacementAttached {
                    replacement: replacement.id(),
                });
            }
            ManagerBinding::Closed(_) => {
                return Err(FocusTreeError::OwnerClosed {
                    node: replacement.id(),
                });
            }
        }
        if !replacement.children.borrow().is_empty() {
            return Err(FocusTreeError::ReplacementNotEmpty {
                replacement: replacement.id(),
            });
        }
        if current.scope_owner.is_some() != replacement.scope_owner.is_some() {
            return Err(FocusTreeError::ReplacementKindMismatch {
                current: current.id(),
                replacement: replacement.id(),
            });
        }

        let manager = current
            .manager()
            .ok_or(FocusTreeError::OwnerClosed { node: current.id() })?;
        let parent = current
            .parent()
            .ok_or(FocusTreeError::StaleAttachment { node: current.id() })?;
        let sibling_index = parent
            .children
            .borrow()
            .iter()
            .position(|child| Rc::ptr_eq(child, current))
            .ok_or(FocusTreeError::StaleAttachment { node: current.id() })?;

        let focused = manager
            .primary_focus()
            .filter(|primary| Rc::ptr_eq(primary, current) || current.has_descendant_node(primary));
        let previous_allowed = current.allows_descendant_focus();
        if focused
            .as_ref()
            .is_some_and(|primary| Rc::ptr_eq(primary, current))
        {
            manager.clear_primary_for_node_replacement(current);
        }

        replacement.apply_flags_unsettled(flags);
        let children = std::mem::take(&mut *current.children.borrow_mut());
        for child in &children {
            *child.parent.borrow_mut() = Some(Rc::downgrade(replacement));
        }
        let _old_children = std::mem::replace(&mut *replacement.children.borrow_mut(), children);

        parent.children.borrow_mut()[sibling_index] = Rc::clone(replacement);
        *replacement.parent.borrow_mut() = Some(Rc::downgrade(&parent));
        *replacement.manager_binding.borrow_mut() = ManagerBinding::Bound(Rc::downgrade(&manager));
        replacement.attached.set(true);
        replacement.bump_attachment_generation();

        current.parent.borrow_mut().take();
        current.attached.set(false);
        *current.manager_binding.borrow_mut() = ManagerBinding::Unbound;
        current.bump_attachment_generation();
        current.retire_if_widget_owned();
        if let Some(scope) = current.as_scope() {
            scope.clear_replaced_state();
        }

        if let Some(scope) = parent.as_scope().or_else(|| parent.enclosing_scope()) {
            scope.forget_subtree(current);
        }
        if let Some(primary) = focused.as_ref()
            && !primary.can_request_focus()
        {
            manager.clear_primary_for_node_replacement(primary);
        }

        let eligibility_changed = previous_allowed != replacement.allows_descendant_focus();
        let replacement_attachment = FocusAttachment::current(replacement);
        let replacement_generation = replacement_attachment.generation.get();

        Ok((
            replacement_attachment,
            FocusReplaceSettlement {
                manager,
                replacement: Rc::clone(replacement),
                replacement_generation,
                previous_primary: focused,
                eligibility_changed,
            },
        ))
    }

    /// Move `node` below this node, or attach it when it has no parent. Returns
    /// the pre-callback [`FocusAttachment`] alongside what a move still owes
    /// (see [`PendingAdoption`]), so callers never re-read the node's generation after
    /// user focus listeners run.
    fn adopt_node_internal(
        self: &Rc<Self>,
        node: &Rc<FocusNode>,
    ) -> Result<(FocusAttachment, Option<PendingAdoption>), FocusTreeError> {
        self.validate_edge(node)?;
        if let Some(parent) = node.parent() {
            if Rc::ptr_eq(&parent, self) {
                node.bump_attachment_generation();
                let attachment = FocusAttachment::current(node);
                return Ok((
                    attachment,
                    Some(PendingAdoption {
                        node: Rc::clone(node),
                        parent: Rc::clone(self),
                        reached: None,
                        focused: false,
                    }),
                ));
            }

            let expected_manager = self.expected_manager()?;
            Self::validate_subtree_owner(node, expected_manager.as_ref())?;
            let manager = node.manager();
            let focused = manager
                .as_ref()
                .and_then(|manager| manager.primary_focus())
                .filter(|primary| Rc::ptr_eq(primary, node) || node.has_descendant_node(primary));
            let reached = node
                .ancestors()
                .all(|ancestor| ancestor.allows_descendant_focus());

            parent
                .children
                .borrow_mut()
                .retain(|held| !Rc::ptr_eq(held, node));
            if let Some(old_scope) = parent.as_scope().or_else(|| parent.enclosing_scope()) {
                old_scope.forget_subtree(node);
            }
            if manager.is_none() && expected_manager.is_some() {
                // Out of a tree that is not live yet into one that is: an attachment.
                node.parent.borrow_mut().take();
                return self.attach_child(node).map(|attachment| (attachment, None));
            }

            *node.parent.borrow_mut() = Some(Rc::downgrade(self));
            self.children.borrow_mut().push(Rc::clone(node));
            node.bump_attachment_generation();
            let attachment = FocusAttachment::current(node);

            return Ok((
                attachment,
                Some(PendingAdoption {
                    node: Rc::clone(node),
                    parent: Rc::clone(self),
                    reached: Some(reached),
                    focused: focused.is_some(),
                }),
            ));
        }

        self.attach_child(node).map(|attachment| (attachment, None))
    }

    fn validate_edge(&self, child: &FocusNode) -> Result<(), FocusTreeError> {
        if self.id == child.id || child.has_descendant_id(self.id) {
            return Err(FocusTreeError::Cycle {
                parent: self.id,
                child: child.id,
            });
        }
        Ok(())
    }

    fn expected_manager(&self) -> Result<Option<Rc<FocusManager>>, FocusTreeError> {
        match &*self.manager_binding.borrow() {
            ManagerBinding::Unbound => Ok(None),
            ManagerBinding::Bound(manager) => manager
                .upgrade()
                .filter(|manager| !manager.is_closed())
                .map(Some)
                .ok_or(FocusTreeError::OwnerClosed { node: self.id }),
            ManagerBinding::Closed(_) => Err(FocusTreeError::OwnerClosed { node: self.id }),
        }
    }

    fn validate_subtree_owner(
        node: &Rc<FocusNode>,
        expected: Option<&Rc<FocusManager>>,
    ) -> Result<(), FocusTreeError> {
        match &*node.manager_binding.borrow() {
            ManagerBinding::Unbound => {}
            ManagerBinding::Closed(_) => {
                return Err(FocusTreeError::OwnerClosed { node: node.id() });
            }
            ManagerBinding::Bound(actual) => {
                let Some(actual) = actual.upgrade() else {
                    return Err(FocusTreeError::OwnerClosed { node: node.id() });
                };
                if actual.is_closed() {
                    return Err(FocusTreeError::OwnerClosed { node: node.id() });
                }
                if expected.is_none_or(|expected| !Rc::ptr_eq(&actual, expected)) {
                    return Err(FocusTreeError::ManagerMismatch { node: node.id() });
                }
            }
        }
        for child in node.children() {
            Self::validate_subtree_owner(&child, expected)?;
        }
        Ok(())
    }

    fn bind_subtree(node: &Rc<FocusNode>, manager: &Rc<FocusManager>) {
        *node.manager_binding.borrow_mut() = ManagerBinding::Bound(Rc::downgrade(manager));
        node.attached.set(true);
        for child in node.children() {
            Self::bind_subtree(&child, manager);
        }
    }

    fn fulfill_pending_subtree(
        node: &Rc<FocusNode>,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        if let Some(cause) = node.pending_focus_request.take() {
            recovery.run(|| {
                let _ = node.request_focus_with(cause);
            });
        }
        for child in node.children() {
            Self::fulfill_pending_subtree(&child, recovery);
            recovery.retire(child);
        }
    }

    /// Retry first-focus intents in scopes rooted inside `node`.
    fn fulfill_pending_first_focus_subtree(
        node: &Rc<FocusNode>,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        if let Some(scope) = node.as_scope() {
            recovery.run(|| {
                scope.fulfill_pending_first_focus();
            });
            recovery.retire(scope);
        }
        for child in node.children() {
            Self::fulfill_pending_first_focus_subtree(&child, recovery);
            recovery.retire(child);
        }
    }

    /// Drop the first-focus intents of scopes rooted inside `node`.
    fn forget_pending_first_focus_subtree(node: &Rc<FocusNode>) {
        if let Some(scope) = node.as_scope() {
            scope.first_focus.set(FirstFocus::Settled);
        }
        for child in node.children() {
            Self::forget_pending_first_focus_subtree(&child);
        }
    }

    /// Retry first-focus intents whose scope contains this node.
    fn fulfill_pending_first_focus_ancestors(
        &self,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        if let Some(scope) = self.as_scope() {
            recovery.run(|| {
                scope.fulfill_pending_first_focus();
            });
            recovery.retire(scope);
        }
        for ancestor in self.ancestors() {
            if let Some(scope) = ancestor.as_scope() {
                recovery.run(|| {
                    scope.fulfill_pending_first_focus();
                });
                recovery.retire(scope);
            }
            recovery.retire(ancestor);
        }
    }

    fn remove_child(self: &Rc<Self>, child: &Rc<FocusNode>) {
        let was_child = self
            .children
            .borrow()
            .iter()
            .any(|held| Rc::ptr_eq(held, child));
        if !was_child {
            return;
        }

        // Removal runs no user code: it is called from a widget's dispose,
        // inside reconciliation. Losing the primary only leaves a marker;
        // `FocusManager::settle_orphaned_focus` publishes the one edge to its
        // successor later.
        if let Some(manager) = child.manager()
            && let Some(primary) = manager.primary_focus()
            && (Rc::ptr_eq(&primary, child) || child.has_descendant_node(&primary))
        {
            manager.record_orphan(OrphanMarker::new(child, &primary));
        }

        self.children
            .borrow_mut()
            .retain(|held| !Rc::ptr_eq(held, child));
        child.parent.borrow_mut().take();
        Self::unbind_subtree(child);

        if let Some(scope) = self.as_scope().or_else(|| self.enclosing_scope()) {
            scope.forget_subtree(child);
        }
    }

    fn unbind_subtree(node: &Rc<FocusNode>) {
        node.attached.set(false);
        *node.manager_binding.borrow_mut() = ManagerBinding::Unbound;
        node.bump_attachment_generation();
        for child in node.children() {
            Self::unbind_subtree(&child);
        }
    }

    pub(super) fn close_owned_tree(
        root: &Rc<FocusNode>,
        tombstone: CloseTombstone,
    ) -> Vec<ClosedFocusNode> {
        // Post-order, siblings in insertion order: a healthy close retires
        // each child's ownership before its parent's (ADR-0127).
        let mut nodes = Vec::new();
        let mut stack = vec![(Rc::clone(root), false)];
        while let Some((node, expanded)) = stack.pop() {
            if expanded {
                nodes.push(node);
            } else {
                stack.push((Rc::clone(&node), true));
                let children = node.children.borrow();
                stack.extend(children.iter().rev().map(|child| (Rc::clone(child), false)));
            }
        }
        let mut retired = Vec::with_capacity(nodes.len());
        for node in nodes {
            node.attached.set(false);
            node.pending_focus_request.set(None);
            *node.manager_binding.borrow_mut() = ManagerBinding::Closed(tombstone.clone());
            node.parent.borrow_mut().take();
            // All child nodes are retained by the snapshot until their own
            // terminal state and outgoing ownership have been committed.
            node.children.borrow_mut().clear();
            let rare = node.rare.get();
            let key_handler = rare.and_then(|rare| rare.on_key_event.take());
            let key_cancel = rare.and_then(|rare| rare.on_key_cancel.take());
            let position = node.position.take();
            let context = node.context.take();
            let group_policy = rare
                .and_then(|rare| rare.traversal_group.take())
                .map(|group| group.policy);
            if let Some(rare) = rare {
                *rare.traversal_overrides.borrow_mut() = FocusTraversalOverrides::default();
            }
            let entry = rare.and_then(|rare| rare.traversal_entry.take());
            let ordered_children = rare.and_then(|rare| rare.ordered_children.take());
            let policy = node.as_scope().map(|scope| {
                scope.first_focus.set(FirstFocus::Settled);
                scope.focus_history.borrow_mut().clear();
                std::mem::replace(
                    &mut *scope.traversal_policy.borrow_mut(),
                    Rc::new(ReadingOrderPolicy),
                )
            });
            retired.push(ClosedFocusNode {
                node,
                key_handler,
                key_cancel,
                position,
                context,
                policy,
                group_policy,
                entry,
                ordered_children,
            });
        }
        retired
    }

    fn bump_attachment_generation(&self) {
        let next = self
            .attachment_generation
            .get()
            .checked_add(1)
            .expect("BUG: focus attachment generation exhausted");
        self.attachment_generation.set(next);
    }

    fn own_can_request_focus(&self) -> bool {
        self.can_request_focus.get()
    }

    fn allows_descendant_focus(&self) -> bool {
        self.descendants_are_focusable() && (!self.is_scope() || self.own_can_request_focus())
    }
}

/// What a removal of the primary focus's subtree leaves for
/// [`FocusManager::settle_orphaned_focus`]: where the successor is looked for.
/// Recorded from the tree as it stood just before the removal; it holds every
/// node weakly.
pub(super) struct OrphanMarker {
    /// Scopes on the chain from `primary` up to the root, innermost first;
    /// scopes at or inside the removed subtree precede enclosing scopes.
    scopes: Vec<Weak<FocusScopeNode>>,
    /// The outermost traversal unit strictly above the removed subtree before
    /// any enclosing scope.
    unit: Option<Weak<FocusNode>>,
    /// The innermost scope's Tab candidates after the removed subtree, in
    /// tree order.
    following: Vec<Weak<FocusNode>>,
}

impl OrphanMarker {
    fn new(removed: &Rc<FocusNode>, primary: &Rc<FocusNode>) -> Self {
        let mut scopes = Vec::new();
        let mut unit = None;
        let mut past_removed = false;
        for node in std::iter::once(Rc::clone(primary)).chain(primary.ancestors()) {
            if let Some(scope) = node.as_scope() {
                scopes.push(Rc::downgrade(&scope));
            } else if past_removed && scopes.is_empty() && node.is_traversal_unit() {
                unit = Some(Rc::downgrade(&node));
            }
            if Rc::ptr_eq(&node, removed) {
                past_removed = true;
            }
        }
        let following = scopes
            .first()
            .and_then(Weak::upgrade)
            .map_or_default(|scope| following_candidates(scope.as_focus_node(), removed));
        Self {
            scopes,
            unit,
            following,
        }
    }

    /// The live unit that contained the removed subtree.
    pub(super) fn unit(&self) -> Option<Rc<FocusNode>> {
        self.unit.as_ref().and_then(Weak::upgrade)
    }

    /// The innermost scope still in the tree, and whether it was `primary`'s
    /// own innermost scope (`index == 0`, so the removal happened inside that
    /// scope rather than detaching a nested scope).
    pub(super) fn surviving_scope(&self) -> Option<(Rc<FocusScopeNode>, bool)> {
        self.scopes.iter().enumerate().find_map(|(index, scope)| {
            scope
                .upgrade()
                .filter(|scope| scope.as_focus_node().is_attached())
                .map(|scope| (scope, index == 0))
        })
    }

    /// The first recorded follower still a Tab candidate inside `scope`.
    pub(super) fn successor_in(&self, scope: &FocusScopeNode) -> Option<Rc<FocusNode>> {
        self.following
            .iter()
            .filter_map(Weak::upgrade)
            .find(|node| {
                node.is_attached()
                    && is_traversable(node)
                    && scope.as_focus_node().has_descendant_node(node)
            })
    }
}

/// Tab candidates of `root` after `removed` in tree order, not descending
/// into traversal units once `removed` has been passed.
fn following_candidates(root: &Rc<FocusNode>, removed: &Rc<FocusNode>) -> Vec<Weak<FocusNode>> {
    let mut following = Vec::new();
    let mut passed = false;
    let mut stack = Vec::new();
    root.push_children_rev(&mut stack);
    while let Some(node) = stack.pop() {
        if Rc::ptr_eq(&node, removed) {
            passed = true;
            continue;
        }
        if passed && is_traversable(&node) {
            following.push(Rc::downgrade(&node));
        }
        if passed && node.is_traversal_unit() {
            continue;
        }
        node.push_children_rev(&mut stack);
    }
    following
}

#[test]
#[cfg(test)]
fn focus_node_identity_exhaustion_preserves_notifications() {
    let manager = FocusManager::new();
    let root = manager.root_scope().id().get();
    let first = FocusNode::create_with_mint(None, None, &AtomicIdMint::starting_after(root));
    // The mint issues its terminal identity and refuses from then on.
    let counter = AtomicIdMint::starting_after(u64::MAX - 1);
    let last = FocusNode::create_with_mint(None, None, &counter);
    manager
        .root_scope()
        .attach_node(&first)
        .expect("first node attaches");
    manager
        .root_scope()
        .attach_node(&last)
        .expect("last node attaches");
    let notifications = Rc::new(RefCell::new(Vec::new()));
    let mut held_listeners = Vec::new();
    for (name, node) in [("first", &first), ("last", &last)] {
        let notifications = Rc::clone(&notifications);
        let node = Rc::downgrade(node);
        let target = node.upgrade().expect("live node");
        held_listeners.push(target.listen(move || {
            let node = node.upgrade().expect("attached node");
            notifications
                .borrow_mut()
                .push((name, node.has_primary_focus()));
        }));
    }
    assert_eq!(
        held_listeners.len(),
        2,
        "both endpoints hold their subscriptions while the matrix runs"
    );
    let _ = first.request_focus();
    let _ = last.request_focus();
    for _ in 0..8 {
        let failure =
            flui_foundation::panic::catch(|| FocusNode::create_with_mint(None, None, &counter))
                .expect_err("exhausted allocator must permanently refuse");
        drop(failure);
    }
    let _ = first.request_focus();
    assert_eq!(
        *notifications.borrow(),
        vec![
            ("first", true),
            ("first", false),
            ("last", true),
            ("last", false),
            ("first", true),
        ],
        "distinct live endpoints remain independently notified after refusal"
    );
    assert!(Rc::ptr_eq(
        &manager.primary_focus().expect("focused node"),
        &first
    ));
    let fresh_counter = AtomicIdMint::starting_after(root.checked_add(1).expect("fresh identity"));
    let fresh = FocusNode::create_with_mint(None, None, &fresh_counter);
    manager
        .root_scope()
        .attach_node(&fresh)
        .expect("fresh node attaches");
    let _ = fresh.request_focus();
    assert!(Rc::ptr_eq(
        &manager.primary_focus().expect("fresh focus"),
        &fresh
    ));
}

impl std::fmt::Debug for FocusNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusNode")
            .field("id", &self.id)
            .field("debug_label", &self.debug_label)
            .field("can_request_focus", &self.can_request_focus())
            .field("skip_traversal", &self.skip_traversal())
            .field("attached", &self.is_attached())
            .field("children_count", &self.children.borrow().len())
            .finish_non_exhaustive()
    }
}

struct AncestorIterator {
    current: Option<Rc<FocusNode>>,
}

impl Iterator for AncestorIterator {
    type Item = Rc<FocusNode>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.current.take()?;
        self.current = node.parent();
        Some(node)
    }
}

struct DescendantIterator {
    stack: Vec<Rc<FocusNode>>,
}

impl Iterator for DescendantIterator {
    type Item = Rc<FocusNode>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        node.push_children_rev(&mut self.stack);
        Some(node)
    }
}

/// Whether a scope still owes the focus to the first of its descendants that can take it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FirstFocus {
    /// Nothing is owed: a descendant had the focus, or the scope was never entered.
    Settled,
    /// The scope was entered with no descendant to focus. Its backing node holds the focus where it
    /// can, and the first descendant that can take it does, once.
    Awaited,
    /// The focus went elsewhere from the scope that waited. What comes into the scope does not take
    /// it back; the wait goes on once the scope itself holds the focus again, as when a menu bar
    /// gives it back.
    Left,
}

/// A scope groups descendants, constrains traversal, and remembers focus.
pub struct FocusScopeNode {
    inner: Rc<FocusNode>,
    focus_history: RefCell<VecDeque<Weak<FocusNode>>>,
    first_focus: Cell<FirstFocus>,
    /// The focus this scope took from [`set_provisional_first_focus`](Self::set_provisional_first_focus)
    /// is a guess until something the user did confirms it: an `autofocus`
    /// descendant may still replace it. Cleared by a non-programmatic focus
    /// move inside the scope, by a final [`set_first_focus`](Self::set_first_focus),
    /// and by the autofocus that replaces it.
    provisional_first_focus: Cell<bool>,
    autofocus: Cell<bool>,
    traps_focus: Cell<bool>,
    traversal_policy: RefCell<Rc<dyn FocusTraversalPolicy>>,
    traversal_edge_behavior: Cell<TraversalEdgeBehavior>,
}

impl FocusScopeNode {
    fn close_mode(&self) -> CloseMode {
        self.inner.close_mode()
    }
    /// Create an unattached focus scope.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Self::create(None)
    }

    /// Create an unattached focus scope with a diagnostics label.
    #[must_use]
    pub fn with_debug_label(label: impl Into<Cow<'static, str>>) -> Rc<Self> {
        Self::create(Some(label.into()))
    }

    fn create(label: Option<Cow<'static, str>>) -> Rc<Self> {
        Rc::new_cyclic(|owner| Self {
            inner: FocusNode::new_scope_backing_node(label, owner.clone()),
            focus_history: RefCell::new(VecDeque::new()),
            first_focus: Cell::new(FirstFocus::Settled),
            provisional_first_focus: Cell::new(false),
            autofocus: Cell::new(false),
            traps_focus: Cell::new(false),
            traversal_policy: RefCell::new(Rc::new(ReadingOrderPolicy)),
            traversal_edge_behavior: Cell::new(TraversalEdgeBehavior::default()),
        })
    }

    pub(crate) fn new_root(manager: Weak<FocusManager>) -> Rc<Self> {
        let scope = Self::with_debug_label("Root Focus Scope");
        *scope.inner.manager_binding.borrow_mut() = ManagerBinding::Bound(manager);
        scope.inner.attached.set(true);
        scope
    }

    /// The backing focus node used in tree edges.
    #[inline]
    pub fn as_focus_node(&self) -> &Rc<FocusNode> {
        &self.inner
    }

    /// Diagnostics identity of the backing node.
    #[inline]
    pub fn id(&self) -> FocusNodeId {
        self.inner.id()
    }

    /// Whether this scope should focus its first descendant after attach.
    #[inline]
    pub fn autofocus(&self) -> bool {
        self.autofocus.get()
    }

    /// Change autofocus behavior.
    pub fn set_autofocus(&self, autofocus: bool) {
        self.autofocus.set(autofocus);
    }

    /// Whether focus is trapped inside this scope.
    #[inline]
    pub fn traps_focus(&self) -> bool {
        self.traps_focus.get()
    }

    /// Replace this scope's owner-local traversal policy.
    pub fn set_traversal_policy(&self, policy: Rc<dyn FocusTraversalPolicy>) {
        if self.inner.is_closed() {
            let mut failure = FocusClosePanic::for_rejection(self.close_mode());
            failure.retire(policy);
            failure.finish();
            return;
        }
        let _prev = std::mem::replace(&mut *self.traversal_policy.borrow_mut(), policy);
    }

    /// Most recently focused structurally live descendant.
    ///
    /// A temporarily detached subtree remains eligible history: requesting
    /// first focus while it is offline queues the remembered node, and
    /// reattachment fulfills that request. Only removal from this scope or
    /// deterministic owner retirement invalidates the entry.
    pub fn focused_child(&self) -> Option<Rc<FocusNode>> {
        let mut history = self.focus_history.borrow_mut();
        while let Some(candidate) = history.front() {
            match candidate.upgrade() {
                Some(node)
                    if !matches!(*node.manager_binding.borrow(), ManagerBinding::Closed(_))
                        && self.inner.has_descendant_node(&node) =>
                {
                    return Some(node);
                }
                Some(_) | None => {
                    history.pop_front();
                }
            }
        }
        None
    }

    /// Drop the first-focus intents still waiting in the scopes inside this
    /// one, which [`set_first_focus`](Self::set_first_focus) on this scope is
    /// about to supersede.
    ///
    /// A route a closing one uncovers restores the focus it remembers; a
    /// nested navigator's route pushed while it was covered asked for the
    /// first focus too, and would otherwise take it the moment the route
    /// becomes focusable again. Intents left in place are fulfilled when an
    /// enclosing node allows its descendants focus again.
    pub fn supersede_inner_first_focus(&self) {
        for child in self.inner.children() {
            FocusNode::forget_pending_first_focus_subtree(&child);
        }
    }

    /// Attach an unbound subtree below this scope.
    pub fn attach_node(
        self: &Rc<Self>,
        node: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        self.inner.attach_child(node)
    }

    /// Move a live subtree below this scope without dropping focus.
    pub fn adopt_node(
        self: &Rc<Self>,
        node: &Rc<FocusNode>,
    ) -> Result<FocusAttachment, FocusTreeError> {
        self.inner.adopt_node(node)
    }

    /// Current edge behavior.
    pub fn traversal_edge_behavior(&self) -> TraversalEdgeBehavior {
        self.traversal_edge_behavior.get()
    }

    /// Set what traversal does at this scope's edge.
    pub fn set_traversal_edge_behavior(&self, behavior: TraversalEdgeBehavior) {
        self.traversal_edge_behavior.set(behavior);
    }

    /// Restore the remembered descendant, or focus the first policy-ordered
    /// descendant.
    ///
    /// If no eligible descendant exists yet, the request remains pending and
    /// primary focus is parked on this scope's backing node. The first
    /// descendant that later becomes eligible consumes the pending request, unless the focus has gone
    /// from this scope to another place or to none: then it waits again once it holds the focus.
    /// This lets a route request focus before its lazily built subtree mounts
    /// without a second manager-side "active scope" state.
    pub fn set_first_focus(self: &Rc<Self>) -> bool {
        self.provisional_first_focus.set(false);
        self.enter_first_focus()
    }

    /// [`set_first_focus`](Self::set_first_focus) for a scope entered for the
    /// first time (a route being pushed): the focus it lands on is a guess that
    /// an `autofocus` descendant may replace until the user moves the focus
    /// inside the scope. Restoring a scope the user already worked in is final,
    /// so it uses `set_first_focus`.
    pub fn set_provisional_first_focus(self: &Rc<Self>) -> bool {
        self.provisional_first_focus.set(true);
        self.enter_first_focus()
    }

    /// Whether the focus was given provisionally, clearing the mark: the
    /// caller is about to replace that focus (or has decided to keep it), so
    /// no later `autofocus` may replace it again.
    pub fn take_provisional_first_focus(&self) -> bool {
        self.provisional_first_focus.replace(false)
    }

    fn enter_first_focus(self: &Rc<Self>) -> bool {
        if matches!(
            *self.inner.manager_binding.borrow(),
            ManagerBinding::Closed(_)
        ) || self
            .inner
            .manager()
            .is_some_and(|manager| manager.is_closed())
        {
            self.first_focus.set(FirstFocus::Settled);
            return false;
        }

        if let Some(target) = self.preferred_first_focus() {
            self.settle_first_focus();
            return matches!(
                enter(&target, FocusCause::Programmatic),
                FocusRequestOutcome::Focused | FocusRequestOutcome::Queued
            );
        }

        self.first_focus.set(FirstFocus::Awaited);
        match self.inner.request_focus() {
            FocusRequestOutcome::Focused
            | FocusRequestOutcome::Queued
            | FocusRequestOutcome::Rejected => true,
            FocusRequestOutcome::OwnerClosed | FocusRequestOutcome::Stale => {
                self.first_focus.set(FirstFocus::Settled);
                false
            }
        }
    }

    /// Prefer focus history, recursively following remembered child scopes,
    /// before falling back to this scope's traversal policy.
    pub(super) fn preferred_first_focus(&self) -> Option<Rc<FocusNode>> {
        let scope_id = self.inner.id();
        if let Some(remembered) = self.focused_child() {
            if let Some(scope) = remembered.as_scope() {
                if let Some(target) = scope.preferred_first_focus()
                    && target.ancestors().any(|parent| parent.id() == scope_id)
                {
                    return Some(target);
                }
            } else if remembered.can_request_focus() {
                // A node focused explicitly may intentionally be skipped by
                // Tab traversal; focus restoration still returns to it.
                return Some(remembered);
            }
        }

        // Under a preserving failure (`sorted_traversal_order` skips user policies and
        // returns empty), fall back to pure tree order so a resumed scope still advances
        // off its backing node to a live eligible descendant without running user policy.
        if self.close_mode() == CloseMode::PreservingFailure {
            return self.collect_focusable_nodes().into_iter().find(|node| {
                is_traversable(node) && node.ancestors().any(|parent| parent.id() == scope_id)
            });
        }

        self.sorted_traversal_order(None).into_iter().find(|node| {
            is_traversable(node) && node.ancestors().any(|parent| parent.id() == scope_id)
        })
    }

    /// Ends the wait for a first focus, as a descendant is about to be asked to take it. The
    /// scope's own queued request, to hold the focus meanwhile, goes with it.
    fn settle_first_focus(&self) {
        self.first_focus.set(FirstFocus::Settled);
        self.inner.pending_focus_request.set(None);
    }

    /// The focus went from this scope, which could have kept it.
    pub(super) fn leave_first_focus(&self) {
        if self.first_focus.get() == FirstFocus::Awaited {
            self.first_focus.set(FirstFocus::Left);
        }
    }

    /// This scope holds the focus itself, again perhaps. Returns `true` when
    /// it resumed waiting from [`FirstFocus::Left`].
    pub(super) fn resume_first_focus(&self) -> bool {
        if self.first_focus.get() == FirstFocus::Left {
            self.first_focus.set(FirstFocus::Awaited);
            true
        } else {
            false
        }
    }

    /// Whether this scope is still waiting for a descendant to take first focus.
    pub(super) fn has_awaited_first_focus(&self) -> bool {
        self.first_focus.get() == FirstFocus::Awaited
    }

    /// Attempt an already-queued first-focus intent after a tree or
    /// focusability change.
    pub(super) fn fulfill_pending_first_focus(self: &Rc<Self>) {
        if self.first_focus.get() != FirstFocus::Awaited {
            return;
        }
        let Some(target) = self.preferred_first_focus() else {
            return;
        };

        // Clear before the synchronous request: focus listeners may mutate
        // this tree reentrantly. A rejected request restores the intent.
        self.settle_first_focus();
        if matches!(
            enter(&target, FocusCause::Programmatic),
            FocusRequestOutcome::Rejected
        ) {
            self.first_focus.set(FirstFocus::Awaited);
        }
    }

    fn clear_replaced_state(&self) {
        self.first_focus.set(FirstFocus::Settled);
        self.focus_history.borrow_mut().clear();
    }

    /// Traversal candidates in policy order.
    ///
    /// The current policy is retained for this call without borrowing the
    /// policy cell across user code. A replacement installed by the policy
    /// applies to the next traversal.
    /// A sorting panic propagates before publishing an order. Policy and node
    /// ownership remains outside that callback's unwind: after a failure,
    /// outgoing values are retained rather than running arbitrary destruction.
    /// During an existing unwind, sorting is skipped and the order is empty.
    pub fn sorted_traversal_order(&self, cursor: Option<&Rc<FocusNode>>) -> Vec<Rc<FocusNode>> {
        self.sorted_traversal_order_with_cache(cursor, &mut Vec::new())
    }

    fn sorted_traversal_order_with_cache(
        &self,
        cursor: Option<&Rc<FocusNode>>,
        cache: &mut GroupOrderCache,
    ) -> Vec<Rc<FocusNode>> {
        let mut nodes = self.collect_focusable_nodes();
        if let Some(cursor) = cursor
            && !nodes.iter().any(|node| Rc::ptr_eq(node, cursor))
            && self.inner.has_descendant_node(cursor)
        {
            nodes.push(Rc::clone(cursor));
        }
        let groups = GroupOrderSnapshot::new(&nodes, &self.inner);
        let policy = Rc::clone(&self.traversal_policy.borrow());
        let mut failure = FocusClosePanic::for_rejection(self.close_mode());
        failure.run(|| policy.order(&mut nodes));
        groups.order(&mut nodes, cache, &mut failure);
        groups.retire(&mut failure);
        failure.retire(policy);
        failure.finish_with(nodes)
    }

    /// Resolve one traversal step without applying it.
    pub fn resolve_traversal(
        &self,
        current: Option<&Rc<FocusNode>>,
        direction: TraversalDirection,
    ) -> ResolvedStep {
        self.resolve_traversal_with_cache(current, direction, &mut Vec::new())
    }

    pub(super) fn resolve_traversal_with_cache(
        &self,
        current: Option<&Rc<FocusNode>>,
        direction: TraversalDirection,
        cache: &mut GroupOrderCache,
    ) -> ResolvedStep {
        let forward = matches!(direction, TraversalDirection::Forward);
        let scope_id = self.inner.id();
        let order = self.sorted_traversal_order_with_cache(current, cache);
        let in_scope = |node: &Rc<FocusNode>| {
            is_traversable(node) && node.ancestors().any(|parent| parent.id() == scope_id)
        };

        let Some(current) = current else {
            let target = if forward {
                order.iter().find(|node| in_scope(node))
            } else {
                order.iter().rev().find(|node| in_scope(node))
            };
            // A scope with nothing to enter ends where it begins, so `LeaveView` leaves from it. The
            // scope around it is `linear_step`'s to enter.
            let nothing = match self.traversal_edge_behavior() {
                TraversalEdgeBehavior::LeaveView => ResolvedStep::Unfocus,
                TraversalEdgeBehavior::ClosedLoop
                | TraversalEdgeBehavior::ParentScope
                | TraversalEdgeBehavior::Stop => ResolvedStep::None,
            };
            return target.map_or(nothing, |node| ResolvedStep::Focus(Rc::clone(node)));
        };

        let Some(position) = order.iter().position(|node| Rc::ptr_eq(node, current)) else {
            return ResolvedStep::None;
        };

        let target = if forward {
            order[position + 1..].iter().find(|node| in_scope(node))
        } else {
            order[..position].iter().rev().find(|node| in_scope(node))
        };
        if let Some(node) = target {
            return ResolvedStep::Focus(Rc::clone(node));
        }

        match self.traversal_edge_behavior() {
            TraversalEdgeBehavior::ParentScope if self.inner.enclosing_scope().is_some() => {
                ResolvedStep::RetryInParent
            }
            TraversalEdgeBehavior::ClosedLoop | TraversalEdgeBehavior::ParentScope => {
                let wrap = if forward {
                    order.iter().find(|node| in_scope(node))
                } else {
                    order.iter().rev().find(|node| in_scope(node))
                };
                wrap.map_or(ResolvedStep::None, |node| {
                    ResolvedStep::Focus(Rc::clone(node))
                })
            }
            TraversalEdgeBehavior::Stop => ResolvedStep::None,
            TraversalEdgeBehavior::LeaveView => ResolvedStep::Unfocus,
        }
    }

    /// Focus the next node in this scope.
    pub fn focus_next_in_scope(&self, current: &Rc<FocusNode>) -> bool {
        self.focus_in_scope(current, TraversalDirection::Forward)
    }

    /// Focus the previous node in this scope.
    pub fn focus_previous_in_scope(&self, current: &Rc<FocusNode>) -> bool {
        self.focus_in_scope(current, TraversalDirection::Backward)
    }

    /// Resolve `current` to a traversal cursor inside this scope: `None` when
    /// `current` is this scope's backing node, `Some(unit)` when `current`'s
    /// traversal unit is a descendant of this scope, or `Err(())` when
    /// `current` lies outside this scope.
    fn cursor_for(&self, current: &Rc<FocusNode>) -> Result<Option<Rc<FocusNode>>, ()> {
        if Rc::ptr_eq(current, &self.inner) {
            return Ok(None);
        }
        let unit = current.traversal_unit();
        if self.inner.has_descendant_node(&unit) {
            Ok(Some(unit))
        } else {
            Err(())
        }
    }

    fn focus_in_scope(&self, current: &Rc<FocusNode>, direction: TraversalDirection) -> bool {
        if self.inner.is_closed() {
            return false;
        }
        if let Some(manager) = self.inner.manager() {
            if manager.is_closed() {
                return false;
            }
            manager.settle_orphaned_focus();
            if manager.is_closed()
                || !self.inner.is_attached()
                || !self
                    .inner
                    .manager()
                    .is_some_and(|owner| Rc::ptr_eq(&owner, &manager))
            {
                return false;
            }
            let Some(scope) = self.inner.as_scope() else {
                return false;
            };
            let Ok(cursor) = self.cursor_for(current) else {
                return false;
            };
            let step = super::traversal::linear_step(&manager, cursor.as_ref(), &scope, direction);
            return Self::perform_with_manager(&manager, step, direction);
        }
        let Ok(cursor) = self.cursor_for(current) else {
            return false;
        };
        self.perform(self.step(cursor.as_ref(), direction), direction)
    }

    /// Resolve a step, following parent-scope edge behavior.
    pub fn step(
        &self,
        current: Option<&Rc<FocusNode>>,
        direction: TraversalDirection,
    ) -> ResolvedStep {
        let mut scope: Option<Rc<FocusScopeNode>> = None;
        loop {
            let step = scope.as_ref().map_or_else(
                || self.resolve_traversal(current, direction),
                |scope| scope.resolve_traversal(current, direction),
            );
            if !matches!(step, ResolvedStep::RetryInParent) {
                return step;
            }
            let node = scope
                .as_ref()
                .map_or_else(|| Rc::clone(&self.inner), |scope| Rc::clone(&scope.inner));
            let Some(parent) = node.enclosing_scope() else {
                return ResolvedStep::None;
            };
            scope = Some(parent);
        }
    }

    fn perform(&self, step: ResolvedStep, direction: TraversalDirection) -> bool {
        match step {
            ResolvedStep::Focus(node) => matches!(
                enter(&node, FocusCause::of_a_step(direction)),
                FocusRequestOutcome::Focused | FocusRequestOutcome::Queued
            ),
            ResolvedStep::Unfocus => {
                if let Some(manager) = self.inner.manager() {
                    manager.unfocus();
                }
                false
            }
            ResolvedStep::None | ResolvedStep::RetryInParent => false,
        }
    }

    pub(crate) fn perform_with_manager(
        manager: &FocusManager,
        step: ResolvedStep,
        direction: TraversalDirection,
    ) -> bool {
        match step {
            ResolvedStep::Focus(node) => {
                let mut failure = FocusClosePanic::for_rejection(node.close_mode());
                let target = node.entry_target(&mut failure);
                let guard = manager.notification_failure_scope(failure.preserving());
                let accepted = failure
                    .invoke(|| manager.request_focus(&target, FocusCause::of_a_step(direction)))
                    .unwrap_or(false);
                guard.preserve(failure.preserving());
                failure.retire(target);
                guard.preserve(failure.preserving());
                failure.retire(node);
                drop(guard);
                failure.finish();
                accepted
            }
            ResolvedStep::Unfocus => {
                manager.unfocus();
                false
            }
            ResolvedStep::None | ResolvedStep::RetryInParent => false,
        }
    }

    /// Makes `node`, a descendant, the one [`set_first_focus`](Self::set_first_focus) goes to while
    /// nothing in this scope had the focus: the wish of an `autofocus` that a scope closed to the
    /// focus refused.
    pub fn prefer_first_focus(&self, node: &Rc<FocusNode>) {
        if self.focused_child().is_none() && self.inner.has_descendant_node(node) {
            self.focus_history
                .borrow_mut()
                .push_front(Rc::downgrade(node));
        }
    }

    /// Record a descendant as most recently focused.
    pub(crate) fn record_focus(&self, node: &Rc<FocusNode>) {
        // Any descendant focus satisfies a queued "first focus" request,
        // including an explicitly focused node excluded from traversal.
        self.first_focus.set(FirstFocus::Settled);
        let mut history = self.focus_history.borrow_mut();
        history.retain(|held| held.upgrade().is_some_and(|held| !Rc::ptr_eq(&held, node)));
        history.push_front(Rc::downgrade(node));
        history.truncate(10);
    }

    fn forget_subtree(&self, subtree: &Rc<FocusNode>) {
        self.focus_history.borrow_mut().retain(|held| {
            held.upgrade().is_some_and(|node| {
                !Rc::ptr_eq(&node, subtree) && !subtree.has_descendant_node(&node)
            })
        });
    }

    fn collect_focusable_nodes(&self) -> Vec<Rc<FocusNode>> {
        traversal_candidates(&self.inner)
    }
}

impl std::fmt::Debug for FocusScopeNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("FocusScopeNode");
        s.field("id", &self.id())
            .field("debug_label", &self.inner.debug_label())
            .field("autofocus", &self.autofocus())
            .field("traps_focus", &self.traps_focus())
            .field("first_focus", &self.first_focus.get());
        match self.focus_history.try_borrow() {
            Ok(history) => {
                let focused = history
                    .iter()
                    .find_map(|weak| weak.upgrade().filter(|node| node.has_focus()))
                    .map(|node| node.id());
                s.field("focused_child", &focused);
            }
            Err(_) => {
                s.field("focused_child", &"<borrowed>");
            }
        }
        s.finish_non_exhaustive()
    }
}

/// The direction through the scope's ordered traversal candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an ordered list is walked forward or backward"
)]
pub enum TraversalDirection {
    /// Move toward the following candidate.
    Forward,
    /// Move toward the preceding candidate.
    Backward,
}

/// What traversal does when it runs off a scope edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TraversalEdgeBehavior {
    /// Wrap to the other end.
    #[default]
    ClosedLoop,
    /// Release focus so the host can move outside this view.
    LeaveView,
    /// Continue in the enclosing scope.
    ParentScope,
    /// Keep current focus.
    Stop,
}

/// A typed traversal intent.
#[derive(Clone, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "traversal carries out each step, and a `_` arm would drop the move"
)]
pub enum ResolvedStep {
    /// Move primary focus to this node.
    Focus(Rc<FocusNode>),
    /// Release primary focus.
    Unfocus,
    /// No focus change.
    #[default]
    None,
    /// Re-resolve the step in the enclosing scope.
    RetryInParent,
}

impl std::fmt::Debug for ResolvedStep {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Focus(node) => f.debug_tuple("Focus").field(&node.id()).finish(),
            Self::Unfocus => f.write_str("Unfocus"),
            Self::None => f.write_str("None"),
            Self::RetryInParent => f.write_str("RetryInParent"),
        }
    }
}

/// Whether Tab may land on `node`.
fn is_traversable(node: &Rc<FocusNode>) -> bool {
    !node.is_scope() && node.can_request_focus() && !node.skip_traversal()
}

/// Tab candidates below `root` in tree order. A traversal unit is one
/// candidate: its descendants are not.
pub(super) fn traversal_candidates(root: &Rc<FocusNode>) -> Vec<Rc<FocusNode>> {
    let mut candidates = Vec::new();
    let mut stack = Vec::new();
    root.push_children_rev(&mut stack);
    while let Some(node) = stack.pop() {
        if !node.is_traversal_unit() {
            node.push_children_rev(&mut stack);
        }
        if is_traversable(&node) {
            candidates.push(node);
        }
    }
    candidates
}

/// Focus `node`, entering it when it is a traversal unit.
fn enter(node: &Rc<FocusNode>, cause: FocusCause) -> FocusRequestOutcome {
    let mut failure = FocusClosePanic::for_rejection(node.close_mode());
    let target = node.entry_target(&mut failure);
    let manager = target.manager();
    let outcome = {
        let guard = manager
            .as_ref()
            .map(|manager| manager.notification_failure_scope(failure.preserving()));
        let outcome = failure
            .invoke(|| target.request_focus_with(cause))
            .unwrap_or(FocusRequestOutcome::Rejected);
        if let Some(guard) = &guard {
            guard.preserve(failure.preserving());
        }
        failure.retire(target);
        outcome
    };
    failure.retire(manager);
    failure.finish();
    outcome
}

/// Orders traversal candidates.
pub trait FocusTraversalPolicy: std::fmt::Debug {
    /// Permutes `nodes` in place, keeping each of them exactly once.
    fn order(&self, nodes: &mut [Rc<FocusNode>]);
}

/// The order the screen is read in: [`ReadingPlace`].
///
/// A node that has no place, because nothing measures it, follows the placed ones in the order
/// the nodes were attached.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadingOrderPolicy;

impl FocusTraversalPolicy for ReadingOrderPolicy {
    fn order(&self, nodes: &mut [Rc<FocusNode>]) {
        if nodes.is_empty() {
            return;
        }
        if let [single] = nodes {
            // Providers are user code: query even a lone candidate so its observation contract holds.
            let _ = single.reading_place();
            return;
        }
        // Providers are user code: each is asked once, before the first comparison.
        let places: SmallVec<[Option<ReadingPlace>; 16]> =
            nodes.iter().map(|node| node.reading_place()).collect();
        let mut order: SmallVec<[usize; 16]> = (0..nodes.len()).collect();
        order.sort_short_by(|&a, &b| match (&places[a], &places[b]) {
            (Some(a), Some(b)) => a.cmp(b),
            (a, b) => b.is_some().cmp(&a.is_some()),
        });
        // Follow forward permutation cycles (`order[dst] = src`) in place using the high bit as a
        // visited mark, allocating no third vector and cloning or retiring no candidate handle.
        const VISITED: usize = 1 << (usize::BITS - 1);
        for start in 0..nodes.len() {
            if (order[start] & VISITED) != 0 {
                continue;
            }
            let mut cur = start;
            loop {
                let next = order[cur] & !VISITED;
                order[cur] |= VISITED;
                if next == start {
                    break;
                }
                nodes.swap(cur, next);
                cur = next;
            }
        }
    }
}

#[cfg(test)]
mod reading_order_perm_tests {
    use super::*;

    fn place(slot: usize) -> ReadingPlace {
        let mut p = ReadingPlace::with_room(1);
        p.enter_child(slot, 0);
        p
    }

    #[test]
    fn reading_order_in_place_cycle_permutation_preserves_stable_attachment_order() {
        let n1 = FocusNode::with_debug_label("n1");
        let n2 = FocusNode::with_debug_label("n2");
        let n3 = FocusNode::with_debug_label("n3");
        let n4 = FocusNode::with_debug_label("n4");
        let n5 = FocusNode::with_debug_label("n5");

        struct FixedPlace(ReadingPlace);
        impl FocusPosition for FixedPlace {
            fn rect(&self) -> Option<Rect<f64>> {
                None
            }
            fn reading_place(&self) -> Option<ReadingPlace> {
                Some(self.0.clone())
            }
        }

        // n3 < n1 < n4 (placed), while n2 and n5 have no place and must stay in attachment order.
        n1.set_position(Rc::new(FixedPlace(place(2))));
        n3.set_position(Rc::new(FixedPlace(place(0))));
        n4.set_position(Rc::new(FixedPlace(place(4))));

        let mut nodes = vec![
            Rc::clone(&n1),
            Rc::clone(&n2),
            Rc::clone(&n3),
            Rc::clone(&n4),
            Rc::clone(&n5),
        ];
        ReadingOrderPolicy.order(&mut nodes);
        let labels: Vec<_> = nodes
            .iter()
            .map(|n| n.debug_label().unwrap_or(""))
            .collect();
        assert_eq!(labels, ["n3", "n1", "n4", "n2", "n5"]);
    }
}
