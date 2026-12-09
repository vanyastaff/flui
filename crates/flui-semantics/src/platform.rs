//! The platform accessibility capability a backend implements.
//!
//! [`PlatformAccessibility`] is defined here, beside the AccessKit translation
//! that produces what it carries, and implemented by the backends in
//! `flui-native`. A window offers it through
//! `flui_native::HostWindow::accessibility`, the
//! same fallible `Option<Rc<dyn _>>` discovery used for text input
//! (ADR-0030) and haptics (ADR-0031): a backend with no accessibility
//! integration returns `None` rather than every window inheriting methods it
//! cannot honor. It is on the host-side subtrait, not on `PlatformWindow`,
//! because its signatures are AccessKit's and the window contract names none
//! (ADR-0082 §1).
//!
//! It lives in this crate rather than the backend crate so the frame runtime
//! that holds and wires a window's bridge can name it without linking a
//! platform backend (ADR-0082 §2, ADR-0083).
//!
//! # It speaks AccessKit, never semantics types
//!
//! No [`SemanticsNode`](crate::SemanticsNode) crosses this seam, although this
//! crate could name one: the translation happens on the producing side, where
//! the tree and its stable identities live, so what a backend receives is an
//! [`accesskit::TreeUpdate`], already translated, and a backend needs to know
//! nothing of the semantics tree.
//!
//! # Both directions
//!
//! - **Out** — [`publish`](PlatformAccessibility::publish) hands the platform a
//!   tree.
//! - **In** — assistive technology attaches, detaches, and requests actions.
//!   Those arrive through listeners registered by the composition root, because
//!   a backend has nothing to call.
//!
//! The inbound `NodeId`s are the same stable `AccessibilityNodeId` values the
//! published tree carried, which is what lets a composition root route an
//! action straight to `SemanticsOwner::resolve_action` with no translation
//! table in between.

use std::rc::Rc;
use std::sync::Arc;

use accesskit::{ActionRequest, TreeUpdate};

/// Notified when assistive technology attaches (`true`) or detaches (`false`).
///
/// A composition root uses this to drive semantics assembly: FLUI does not
/// build a semantics tree until something is listening (a refcount of
/// interested listeners). Assembly costs a tree walk per frame, so leaving
/// it on unconditionally would charge every user for a feature almost none of
/// them have enabled.
///
/// The listener may publish from inside the call: a whole tree it publishes
/// as it is told of an attach answers the assistive technology's first
/// question.
pub type AccessibilityActivationListener = Arc<dyn Fn(bool) + Send + Sync>;

/// Receives an action requested by assistive technology.
///
/// [`ActionRequest::target_node`] is the stable node id from the last published
/// tree. It may name a node that has since been removed — assistive technology
/// acts on the snapshot it last read — so a handler resolves rather than
/// assumes, and treats a miss as a graceful drop.
///
/// The request also carries [`ActionRequest::target_tree`]. A window publishes one tree,
/// [`TreeId::ROOT`](accesskit::TreeId::ROOT), and the presentation the request is stamped
/// with decides which window it reaches; a request for any other tree is refused when it is
/// decoded ([`ActionDecodeError::UnknownTree`](crate::ActionDecodeError::UnknownTree)).
pub type AccessibilityActionListener = Arc<dyn Fn(ActionRequest) + Send + Sync>;

/// Receives where the assistive technology's own cursor (VoiceOver,
/// TalkBack) is: the stable id of the node it reads, or `None` once it leaves
/// the window's tree. Distinct from input focus, which the application owns
/// and publishes as the tree's `focus`.
pub type AssistiveFocusListener = Arc<dyn Fn(Option<accesskit::NodeId>) + Send + Sync>;

/// Whether an adapter tells where the assistive technology's cursor is.
///
/// A widget that should act on it, such as a carousel that stops moving
/// while a screen reader reads it, asks first: where the platform keeps the
/// cursor to itself, it relies on input focus and hover instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum AssistiveFocusSupport {
    /// The adapter calls its [`AssistiveFocusListener`] each time the cursor moves.
    Reported,
    /// The platform, or FLUI's adapter for it, does not say where the cursor
    /// is ([docs/gaps.md, "Accessibility bridge fidelity"](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements)).
    #[default]
    Unreported,
}

/// How an adapter tells assistive technology that the innermost route of
/// the window's tree changed (ADR-0204 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum RouteChangeSupport {
    /// The adapter conveys a [`RouteChange`] through the platform's own
    /// notice of a new screen or pane, told through
    /// [`PlatformAccessibility::route_changed`].
    Native,
    /// The platform has no such notice: the semantics owner speaks the new
    /// route's name as a polite announcement in the update that shows it.
    #[default]
    Announced,
}

/// How the innermost route of a published tree changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RouteChangeKind {
    /// A route covered the one before it, which is still in the tree.
    Pushed,
    /// The route before it left the tree, and this route, published under it
    /// before, is the innermost again.
    Popped,
    /// The route before it left the tree, and this one is new.
    Replaced,
}

/// The innermost route of a published tree changed: the node that scopes it,
/// its name, and how it changed. Raised once per flush that changes it, never
/// for the first route a tree publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteChange {
    route: accesskit::NodeId,
    name: Option<String>,
    kind: RouteChangeKind,
}

impl RouteChange {
    pub(crate) fn new(
        route: accesskit::NodeId,
        name: Option<String>,
        kind: RouteChangeKind,
    ) -> Self {
        Self { route, name, kind }
    }

    /// The published node that scopes the route.
    #[must_use]
    pub fn route(&self) -> accesskit::NodeId {
        self.route
    }

    /// The route's name: the label of the node that names it, or a modal
    /// dialog's own name. `None` for a route nothing names.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// How the route changed.
    #[must_use]
    pub fn kind(&self) -> RouteChangeKind {
        self.kind
    }
}

/// Told each [`RouteChange`] once the update that shows it is delivered, by
/// a semantics owner whose adapter conveys route changes
/// [natively](RouteChangeSupport::Native).
pub type RouteChangeSink = Rc<dyn Fn(RouteChange)>;

/// Platform capability for exposing one window's accessibility tree.
///
/// The window's owner thread holds and calls it (ADR-0327 §1). The listeners it
/// is handed stay `Send + Sync`, since an adapter calls them from the thread
/// its platform speaks on, such as AT-SPI's D-Bus thread.
pub trait PlatformAccessibility {
    /// Hand the platform an update — incremental or self-contained.
    ///
    /// `SemanticsOwner::flush` publishes incrementally: most updates carry
    /// only the nodes that changed, with `TreeUpdate::tree` set to `None`.
    /// An update whose `tree` metadata is present is the producer's promise
    /// that it is **self-contained** (the initializing publish, a root
    /// change, and every reconnect-driven `send_full_tree`) — the only kind
    /// an implementation may retain to answer a late-activating screen
    /// reader on its own.
    ///
    /// Taken **by value** so an implementation can move it into the
    /// platform's own update call instead of cloning. An implementation with
    /// nothing attached simply drops it, which costs nothing the caller had
    /// not already spent building it.
    fn publish(&self, update: TreeUpdate);

    /// Whether assistive technology is currently attached.
    ///
    /// Advisory rather than a gate: it can go stale between the check and the
    /// call, so [`publish`](Self::publish) re-checks. Useful for diagnostics
    /// and for a composition root deciding whether assembly is worth starting.
    fn is_active(&self) -> bool;

    /// Register the attach/detach listener, replacing any previous one.
    fn set_activation_listener(&self, listener: AccessibilityActivationListener);

    /// Register the inbound-action listener, replacing any previous one.
    fn set_action_listener(&self, listener: AccessibilityActionListener);

    /// Whether this adapter tells where the assistive technology's cursor is.
    /// Each adapter states it: a host that starts reporting it changes this
    /// answer, and the platform parity table with it.
    fn assistive_focus_support(&self) -> AssistiveFocusSupport;

    /// Register the listener told where the assistive technology's cursor is,
    /// replacing any previous one. An adapter whose
    /// [`assistive_focus_support`](Self::assistive_focus_support) is
    /// [`Unreported`](AssistiveFocusSupport::Unreported) never calls it.
    fn set_assistive_focus_listener(&self, listener: AssistiveFocusListener) {
        drop(listener);
    }

    /// How this adapter tells assistive technology that the innermost route
    /// changed. Each adapter with a native notice of a new screen or pane
    /// says [`Native`](RouteChangeSupport::Native); the rest leave the owner
    /// to announce the route's name.
    fn route_change_support(&self) -> RouteChangeSupport {
        RouteChangeSupport::Announced
    }

    /// Convey `change` through the platform's notice of a new screen or pane,
    /// after the update that shows the route was published. Called only on an
    /// adapter whose [`route_change_support`](Self::route_change_support) is
    /// [`Native`](RouteChangeSupport::Native).
    fn route_changed(&self, change: RouteChange) {
        drop(change);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use static_assertions::assert_not_impl_any;

    use super::*;

    assert_not_impl_any!(dyn PlatformAccessibility: Send, Sync);

    struct OwnerLocalAccessibility {
        active: Rc<Cell<bool>>,
        updates: Rc<Cell<u32>>,
    }

    impl PlatformAccessibility for OwnerLocalAccessibility {
        fn publish(&self, _: TreeUpdate) {
            self.updates.set(self.updates.get() + 1);
        }

        fn is_active(&self) -> bool {
            self.active.get()
        }

        fn set_activation_listener(&self, listener: AccessibilityActivationListener) {
            drop(listener);
        }

        fn set_action_listener(&self, listener: AccessibilityActionListener) {
            drop(listener);
        }

        fn assistive_focus_support(&self) -> AssistiveFocusSupport {
            AssistiveFocusSupport::Unreported
        }
    }

    #[test]
    fn owner_local_accessibility_bridge_needs_no_thread_bounds() {
        let active = Rc::new(Cell::new(true));
        let updates = Rc::new(Cell::new(0));
        let bridge: Rc<dyn PlatformAccessibility> = Rc::new(OwnerLocalAccessibility {
            active: Rc::clone(&active),
            updates: Rc::clone(&updates),
        });
        assert!(bridge.is_active());
        bridge.publish(TreeUpdate {
            nodes: Vec::new(),
            tree: None,
            tree_id: accesskit::TreeId::ROOT,
            focus: accesskit::NodeId(1),
        });
        assert_eq!(updates.get(), 1);
    }
}
