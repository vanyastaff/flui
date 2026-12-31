//! Presentation-owner terminal cleanup. No application API or semver promise.

pub use crate::close::CloseMode;
use crate::close::CloseTombstone;
pub use crate::pointer::interaction_lane::DispatchCustody;
use crate::{focus::FocusManager, text_input::TextInputOwner};

/// Give one presentation independently withdrawable registration authority.
pub fn presentation_dispatch(
    handle: &crate::pointer::InteractionDispatchHandle,
) -> crate::pointer::InteractionDispatchHandle {
    handle.scoped_owner()
}

/// Withdraw a presentation's registered targets on the owner thread.
pub fn close_dispatch(handle: &crate::pointer::InteractionDispatchHandle, mode: CloseMode) {
    handle.close_owner(mode);
}

/// Withdraw a presentation's dispatch authority on the owner thread, keeping
/// its captures until [`retire_dispatch`]: a presentation closes every other
/// capability before any of them is destroyed (ADR-0123).
pub fn withdraw_dispatch(
    handle: &crate::pointer::InteractionDispatchHandle,
    mode: CloseMode,
) -> Option<DispatchCustody> {
    handle.withdraw_owner(mode)
}

/// [`withdraw_dispatch`] through the physical lane, without TLS activation.
pub fn withdraw_dispatch_in(
    lane: &crate::pointer::InteractionLane,
    handle: &crate::pointer::InteractionDispatchHandle,
    mode: CloseMode,
) -> Option<DispatchCustody> {
    handle.withdraw_owner_in(lane, mode)
}

/// Destroy what [`withdraw_dispatch`] withdrew, or retain it in preserving mode.
pub fn retire_dispatch(custody: DispatchCustody, mode: CloseMode) {
    custody.retire(mode);
}

/// Withdraw through the physical lane during UI runtime destruction, without TLS activation.
pub fn close_dispatch_in(
    lane: &crate::pointer::InteractionLane,
    handle: &crate::pointer::InteractionDispatchHandle,
    mode: CloseMode,
) {
    handle.close_owner_in(lane, mode);
}

/// Whether `key` only modifies other keys: pressed alone it says nothing of its own.
#[must_use]
pub fn is_modifier(key: &flui_platform::input::keyboard::Key) -> bool {
    crate::focus::is_modifier(key)
}

/// Close the focus owner under the presentation's current recovery policy.
pub fn close_focus(owner: &FocusManager, mode: CloseMode) {
    owner.close_with_mode(mode);
}

/// Refuse later focus requests without running user code; [`close_focus`]
/// still retires the owner. A UI runtime closing several presentations withdraws
/// every one before any of them runs a callback (ADR-0123).
pub fn withdraw_focus(owner: &FocusManager) {
    owner.withdraw();
}

pub use crate::focus::focus_scope::{
    FocusAttachSettlement, FocusNodeFlags, FocusReplaceSettlement, OrderedChildren,
};

/// Register a logical-child-order callback on `node` for traversal units whose
/// children mount out of logical order (such as lazy lists).
pub fn register_ordered_children(
    node: &std::rc::Rc<crate::focus::FocusNode>,
    children: OrderedChildren,
) -> crate::focus::FocusNodeRegistration {
    node.register_ordered_children(children)
}

/// Return `node`'s registered logical children, or `None` when `node` does not
/// declare a custom child order.
#[must_use]
pub fn ordered_children(
    node: &crate::focus::FocusNode,
) -> Option<Vec<std::rc::Rc<crate::focus::FocusNode>>> {
    node.ordered_children()
}

/// Mark `node` as created by a widget for itself: once that widget detaches
/// it (on dispose) or replaces it, a request on it answers
/// [`FocusRequestOutcome::Stale`](crate::focus::FocusRequestOutcome::Stale) instead
/// of waiting for an attachment that will never come.
pub fn mark_widget_owned(node: &crate::focus::FocusNode) {
    node.mark_widget_owned();
}

/// Structurally attach `child` under `parent` and apply `flags` without
/// running user focus listeners. The caller stores the returned
/// [`FocusAttachment`](crate::focus::FocusAttachment) and installs its node
/// registrations before calling [`FocusAttachSettlement::settle`], so a
/// refused attach touches nothing on `child` and a panicking focus listener or
/// registration teardown never drops the live attachment.
pub fn attach_focus_node_unsettled(
    parent: &std::rc::Rc<crate::focus::FocusNode>,
    child: &std::rc::Rc<crate::focus::FocusNode>,
    flags: FocusNodeFlags,
) -> Result<(crate::focus::FocusAttachment, FocusAttachSettlement), crate::focus::FocusTreeError> {
    parent.attach_node_unsettled(child, flags)
}

/// Structurally replace `attachment`'s node with `replacement` and apply
/// `flags` without running user focus listeners. The caller commits its
/// zero-user-code ownership state (including the returned
/// [`FocusAttachment`](crate::focus::FocusAttachment)), calls
/// [`FocusReplaceSettlement::settle`], and defers retiring old registrations
/// and installing new registrations until after `settle()`, so a refused
/// replacement touches nothing on `replacement` and no user `Drop` can panic
/// or re-enter `FocusManager` while primary focus is transiently cleared.
pub fn replace_focus_node_unsettled(
    attachment: &crate::focus::FocusAttachment,
    replacement: &std::rc::Rc<crate::focus::FocusNode>,
    flags: FocusNodeFlags,
) -> Result<(crate::focus::FocusAttachment, FocusReplaceSettlement), crate::focus::FocusTreeError> {
    attachment.replace_node_unsettled(replacement, flags)
}

/// Refuse later text-input callers without running user code;
/// [`close_text_input`] still disables the platform and retires the clients.
pub fn withdraw_text_input(owner: &TextInputOwner) {
    owner.withdraw();
}

/// Close text input under the presentation's current recovery policy.
pub fn close_text_input(owner: &TextInputOwner, mode: CloseMode) {
    owner.close_with_mode(mode);
}

/// Withdraw cached routes and gesture admission for a terminal presentation.
pub fn close_gestures(owner: &crate::binding::GestureBinding, mode: CloseMode) {
    owner.close_with_mode(mode);
}

/// Install the owning presentation's weak frame-request hook for logical capture
/// release, hover-unfreeze refresh, and arena deadline/observer wakes.
pub fn set_pointer_capture_wake(
    owner: &crate::binding::GestureBinding,
    wake: std::rc::Weak<dyn Fn()>,
) {
    owner.set_pointer_capture_wake(wake);
}

/// Sample gesture deadlines under the presentation's failure custody.
pub fn tick_deadlines_with_recovery(
    owner: &crate::binding::GestureBinding,
    now: web_time::Instant,
    recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
) {
    owner.deadlines_with_recovery(now, true, recovery);
}

/// Refresh scheduling observation during a guard-free owner operation.
pub fn refresh_deadlines_with_recovery(
    owner: &crate::binding::GestureBinding,
    now: web_time::Instant,
    recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
) {
    owner.deadlines_with_recovery(now, false, recovery);
}

/// Read the last owner scheduling observation without executing member code.
#[must_use]
pub fn next_deadline_snapshot(
    owner: &crate::binding::GestureBinding,
) -> Option<flui_platform::EventTime> {
    owner.arena().next_deadline_snapshot()
}

/// The instant a deadline on `owner`'s event timeline names on its clock, for
/// the host's native wake; `None` when it lies past the last instant the
/// platform represents, a deadline no wake can reach.
#[must_use]
pub fn wake_instant(
    owner: &crate::binding::GestureBinding,
    deadline: flui_platform::EventTime,
) -> Option<web_time::Instant> {
    owner.instant_at(deadline)
}

/// Read ordinary deadline demand, excluding quarantined discovery and polling.
#[must_use]
pub fn has_pending_deadlines_snapshot(owner: &crate::binding::GestureBinding) -> bool {
    owner.arena().has_pending_deadlines_snapshot()
}

/// Withdraw mouse publication and callback ownership for a terminal presentation.
pub fn close_mouse_tracker(owner: &crate::pointer::MouseTracker, mode: CloseMode) {
    owner.close_with_mode(mode);
}

/// The reentry window of one presentation close, across every owner it closes.
///
/// A destructor or platform callback run by one owner's close can reenter
/// another owner that closed earlier in the same presentation close. While
/// this window is held, such a rejection follows the close's retention policy
/// once [`Self::preserve`] marked it preserving; after the window is dropped,
/// rejections through stale handles retire normally again.
#[derive(Debug, Default)]
pub struct CloseWindow {
    terminals: Vec<CloseTombstone>,
}

impl CloseWindow {
    /// An empty window; add each owner the presentation closes.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hold a presentation dispatch owner's window, or a raw handle's lane window.
    pub fn dispatch(&mut self, handle: &crate::pointer::InteractionDispatchHandle) {
        self.hold(handle.close_tombstone());
    }

    /// Hold the window of a presentation's focus owner.
    pub fn focus(&mut self, owner: &FocusManager) {
        self.hold(owner.close_tombstone());
    }

    /// Hold the window of a presentation's text-input owner.
    pub fn text_input(&mut self, owner: &TextInputOwner) {
        self.hold(owner.close_tombstone());
    }

    /// Hold the windows of a presentation's gesture binding, its arena,
    /// pointer router and mouse tracker.
    pub fn gestures(&mut self, owner: &crate::binding::GestureBinding) {
        for terminal in owner.close_tombstones() {
            self.hold(terminal);
        }
    }

    /// The presentation close owes a failure: every owner it closes, earlier
    /// or later, retains what it withdraws or rejects from now on.
    pub fn preserve(&self) {
        for terminal in &self.terminals {
            terminal.preserve();
        }
    }

    fn hold(&mut self, terminal: CloseTombstone) {
        terminal.enter_close();
        self.terminals.push(terminal);
    }
}

impl Drop for CloseWindow {
    fn drop(&mut self) {
        for terminal in &self.terminals {
            terminal.exit_close();
        }
    }
}
