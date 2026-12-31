//! Owner-local keyboard focus manager.
//!
//! A [`FocusManager`] is explicitly owned by one presentation. It is neither
//! global nor thread-local. Nodes reach it only through the weak owner stored
//! when their subtree is attached below [`FocusManager::root_scope`].

use crate::containment::keep_first;
use smallvec::SmallVec;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
};

use flui_foundation::panic::{PanicRecovery, RecoveryScope};
use flui_foundation::{Notifier, Subscription};
use flui_platform::EventTime;
use flui_platform::input::keyboard::{
    Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey,
};

use crate::containment::{FirstPanic, catch, caught};
use crate::focus::focus_scope::{
    FocusCause, FocusNode, FocusScopeNode, KeyEventHandler, KeyEventResult, OrphanMarker,
    TraversalDirection,
};
use crate::focus::key_ledger::{self, Admission, HeldPress, InputModality, KeyId, KeyLedger};

/// Callback invoked after primary focus or its focus-tree ancestry changes.
pub type FocusChangeCallback = Rc<dyn Fn(Option<Rc<FocusNode>>, Option<Rc<FocusNode>>)>;

/// What one committed focus transition publishes: `(previous, new)`, delivered
/// by reference through the manager's listener channel.
pub type FocusChange = (Option<Rc<FocusNode>>, Option<Rc<FocusNode>>);

/// A global key handler could not be registered with this presentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlobalKeyRegistrationError {
    /// The presentation's focus owner has permanently closed.
    #[error("global key handler owner is closed")]
    OwnerClosed,
    /// No new registration identity can be allocated without reuse.
    #[error("global key handler registration identity capacity exhausted")]
    IdentityExhausted,
}

/// Scoped ownership of one presentation's global key handler.
///
/// Dropping the token withdraws only this registration before retiring its
/// callback captures. A withdrawal during dispatch revokes a later snapshot
/// entry immediately; a re-registration waits until the next dispatch.
/// The token holds its manager weakly and is inert after manager teardown.
/// Healthy retirement can propagate a capture's panic; retirement while an
/// earlier failure is owed follows the owner's panic-preservation policy.
#[must_use = "retain this registration while the global key handler should remain installed"]
#[derive(Debug)]
pub struct GlobalKeyRegistration {
    owner: Weak<FocusManager>,
    registration: u64,
}

impl Drop for GlobalKeyRegistration {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            owner.remove_global_key_handler(self.registration);
        }
    }
}

pub(super) use crate::close::ClosePanic as FocusClosePanic;
use crate::close::{CloseMode, CloseTombstone};

/// Presentation-owned focus state and root focus tree.
///
/// # Focus-change notification ordering
///
/// `request_focus`/[`Self::unfocus`] apply and publish a focus transition
/// synchronously: commit the new primary, notify every focus-tree node
/// whose focused ancestry changed, then publish `(previous, new)` to every
/// [`FocusChangeCallback`] registered via [`Self::listen`]. A
/// listener that itself calls `request_focus`/`unfocus` from inside that
/// publication — a reentrant request — is never applied inline: it is
/// queued, then re-validated (attached, focusable, still owned by this
/// manager — see the private `is_eligible` predicate) immediately before
/// its turn, and applied only once every currently in-flight notification
/// has finished publishing, in the order it was requested (FIFO). A
/// target that lost eligibility while it waited — a later listener in the
/// same chain detached it, revoked its focusability, or reparented it
/// elsewhere — is skipped rather than committed stale. By the time the
/// outermost `request_focus`/`unfocus` call returns,
/// [`Self::primary_focus`] and the last edge any listener observed always
/// agree — no listener can observe a stale destination (issue #1040). The
/// crate-internal node-replacement completion publishes its own outer
/// edge under this same guard; [`Self::close`] does not participate in it
/// at all — see its own doc for the distinct contract it keeps instead. A
/// reentrant chain that never settles (two listeners that keep
/// re-requesting each other) is bounded: past a fixed per-call budget of
/// applications, the remaining queue is dropped with a single
/// `tracing::warn!`. A listener failure is contained until every
/// still-registered observer receives the committed edge and all accepted
/// queued requests have been revalidated and drained. The first failure
/// then propagates; a competing failure cannot erase later accepted work
/// or replace that first failure. The notification-depth guard decrements
/// on both normal return and an unexpected unwind.
/// See `## Mapping decisions` in `crates/flui-interaction/docs/ARCHITECTURE.md`
/// for why transitions apply synchronously rather than being deferred.
pub struct FocusManager {
    root_scope: Rc<FocusScopeNode>,
    primary_focus: RefCell<Option<Rc<FocusNode>>>,
    /// What brought the primary focus where it is.
    primary_cause: Cell<FocusCause>,
    /// The primary focus and its ancestors, nearest first, as their listeners last heard of them.
    /// A removal or a move changes the ancestors of a focused node without a transition, so what
    /// the next edge tells whom is read from here and not from the tree.
    told_path: RefCell<SmallVec<[Weak<FocusNode>; 16]>>,
    /// The focus-change listeners on the notification channel: membership,
    /// snapshot delivery and withdrawal are the channel's.
    listeners: Notifier<FocusChange>,
    /// Each handler under the registration number it was added with, so a
    /// dispatch snapshot names registrations rather than allocations.
    global_key_handlers: RefCell<Vec<(u64, KeyEventHandler)>>,
    next_global_key_handler: Cell<u64>,
    /// Nodes that asked to start a key's walk while nothing is focused,
    /// oldest first ([`Self::claim_unfocused_keys`]).
    unfocused_key_claims: RefCell<Vec<Weak<FocusNode>>>,
    closed: Cell<bool>,
    /// Whether [`Self::close_with_mode`] ran; [`Self::withdraw`] only sets
    /// `closed`, so a later close still retires what the manager holds.
    retired: Cell<bool>,
    close_mode: CloseTombstone,
    /// Failure policy while observer or queued-retirement user code is running.
    /// Nested calls restore the previous policy rather than clearing an outer failure.
    notification_failure: Cell<CloseMode>,
    /// Depth of the commit+notify transaction currently publishing a focus
    /// transition. Zero between transitions; `>0` while node or manager
    /// listeners for that transition are running, including reentrant
    /// nesting.
    notification_depth: Cell<u32>,
    /// Focus transitions requested while `notification_depth` is nonzero.
    /// `None` means [`Self::unfocus`]. Drained FIFO by
    /// [`Self::drain_pending_focus_transitions`] once the outermost
    /// notification finishes.
    pending_focus_transitions: RefCell<VecDeque<(Option<Rc<FocusNode>>, FocusCause)>>,
    /// Whether focus is shown: the last pointer press or keyboard use.
    modality: Cell<InputModality>,
    /// Counts committed traversal transitions, so key dispatch can tell
    /// whether its key moved focus by traversal.
    traversal_transitions: Cell<u64>,
    /// Counts every committed transition ([`Self::transitions`]).
    transitions: Cell<u64>,
    /// Held keys and the unit that received each key-down.
    key_ledger: RefCell<KeyLedger>,
    /// The key of the last key-down, where no modifier was held with it and
    /// nothing else was pressed since ([`Self::is_tap`]).
    pressed_alone: RefCell<Option<KeyId>>,
    /// Set when a removal took the primary focus out of the tree; the primary
    /// stays on the removed node until [`Self::settle_orphaned_focus`].
    orphan: RefCell<Option<OrphanMarker>>,
}

/// RAII scope for one nested level of [`FocusManager::notification_depth`].
///
/// `enter` increments on construction; `Drop` decrements unconditionally,
/// including when the drop runs while unwinding — a listener that panics
/// mid-notification must not leave `notification_depth` stuck above zero,
/// or every later `request_focus`/`unfocus` on that manager would queue
/// forever instead of applying. Accepted requests remain delivery debt even
/// after an unexpected unwind: this guard restores only the depth. It never
/// destroys queued node ownership or invokes diagnostic subscribers in Drop.
/// Ordinary listener failures are contained until the outer FIFO drain finishes.
struct NotificationDepthGuard<'a> {
    depth: &'a Cell<u32>,
}

impl<'a> NotificationDepthGuard<'a> {
    fn enter(depth: &'a Cell<u32>) -> Self {
        depth.set(depth.get() + 1);
        Self { depth }
    }
}

impl Drop for NotificationDepthGuard<'_> {
    fn drop(&mut self) {
        self.depth.set(self.depth.get() - 1);
    }
}

/// A focused node, or none, and its ancestors, innermost first.
type FocusPath = SmallVec<[Rc<FocusNode>; 16]>;

/// Makes a caught failure visible to nested owner cleanup without retaining
/// that policy after the observer call has returned to its caller.
pub(super) struct NotificationFailureGuard<'a> {
    mode: &'a Cell<CloseMode>,
    previous: CloseMode,
}

impl NotificationFailureGuard<'_> {
    pub(super) fn preserve(&self, preserving: bool) {
        if preserving {
            self.mode.set(CloseMode::PreservingFailure);
        }
    }
}

impl Drop for NotificationFailureGuard<'_> {
    fn drop(&mut self) {
        self.mode.set(self.previous);
    }
}

impl FocusManager {
    /// Maximum reentrant focus transitions applied per outermost
    /// `request_focus`/`unfocus`/`close` call.
    ///
    /// FLUI applies focus transitions synchronously (unlike a
    /// microtask-deferred model, which merely yields a frame per bounce), so
    /// two listeners that keep redirecting focus to each other would
    /// otherwise spin the caller forever. Past the budget,
    /// [`Self::drain_pending_focus_transitions`] drops whatever is left
    /// and warns once. The budget counts *applications* — queued
    /// transitions that actually commit a change — not queue pops: a
    /// queued entry that turns out to already name the current primary,
    /// or whose target lost eligibility while it waited (see
    /// [`Self::is_eligible`]), is skipped for free and never touches the
    /// counter.
    const REENTRANT_FOCUS_DRAIN_BUDGET: usize = 32;

    /// Create an isolated focus owner and its attached root scope.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new_cyclic(|manager| Self {
            root_scope: FocusScopeNode::new_root(manager.clone()),
            primary_focus: RefCell::new(None),
            primary_cause: Cell::new(FocusCause::Programmatic),
            told_path: RefCell::new(SmallVec::new()),
            listeners: Notifier::new(),
            global_key_handlers: RefCell::new(Vec::new()),
            next_global_key_handler: Cell::new(0),
            unfocused_key_claims: RefCell::new(Vec::new()),
            closed: Cell::new(false),
            retired: Cell::new(false),
            close_mode: CloseTombstone::default(),
            notification_failure: Cell::new(CloseMode::Ordinary),
            notification_depth: Cell::new(0),
            pending_focus_transitions: RefCell::new(VecDeque::new()),
            modality: Cell::new(InputModality::Pointer),
            traversal_transitions: Cell::new(0),
            transitions: Cell::new(0),
            key_ledger: RefCell::new(KeyLedger::default()),
            pressed_alone: RefCell::new(None),
            orphan: RefCell::new(None),
        })
    }

    /// Root of this manager's focus tree.
    #[inline]
    pub fn root_scope(&self) -> &Rc<FocusScopeNode> {
        &self.root_scope
    }

    /// Current primary focus node.
    #[inline]
    pub fn primary_focus(&self) -> Option<Rc<FocusNode>> {
        self.primary_focus.borrow().clone()
    }

    /// How many times the primary focus has moved in this manager, a move to nothing included:
    /// two readings that agree saw the focus on one node, and nothing in between.
    #[inline]
    #[must_use]
    pub fn transitions(&self) -> u64 {
        self.transitions.get()
    }

    pub(super) fn notification_failure_mode(&self) -> CloseMode {
        if self.notification_failure.get() == CloseMode::PreservingFailure {
            CloseMode::PreservingFailure
        } else {
            self.close_mode.mode()
        }
    }

    pub(super) fn notification_failure_scope(
        &self,
        preserving: bool,
    ) -> NotificationFailureGuard<'_> {
        let guard = NotificationFailureGuard {
            mode: &self.notification_failure,
            previous: self.notification_failure.get(),
        };
        guard.preserve(preserving);
        guard
    }

    /// A notification guard latched from the round's own failure state: set
    /// before and after each channel notify, so a rejection made while the
    /// round owes a failure reads preserving.
    fn notification_round_guard(&self, round: &PanicRecovery) -> NotificationFailureGuard<'_> {
        self.notification_failure_scope(round.has_failure())
    }

    /// A fresh transition round: the foundation receipt whose first failure
    /// resumes at the round's tail. A preserving ambient mode (the tombstone
    /// of a preserving close, or the notification latch) seeds the round, so
    /// everything it catches is discarded at `finish` exactly as a
    /// `PreservingFailure` close discards.
    fn focus_round(&self) -> PanicRecovery {
        Self::focus_round_seeded(self.notification_failure_mode())
    }

    fn focus_round_seeded(mode: CloseMode) -> PanicRecovery {
        let mut round = PanicRecovery::new();
        if mode == CloseMode::PreservingFailure {
            round.inherit_failure();
        }
        round
    }

    /// Whether this manager currently has primary focus.
    #[inline]
    pub fn is_focused(&self) -> bool {
        self.primary_focus.borrow().is_some()
    }

    /// Accepted — applied immediately, or, when requested from inside a
    /// focus-change listener, queued and applied after the in-flight
    /// notification completes (see the type-level ordering contract).
    /// Returns `true` whenever the request is accepted, regardless of
    /// which of the two happens.
    pub(crate) fn request_focus(&self, node: &Rc<FocusNode>, cause: FocusCause) -> bool {
        // Ownership is checked first, ahead of `is_eligible`, purely so a
        // foreign-manager request gets its own distinct warning rather than
        // the generic silent rejection the other conditions share.
        if !self.owns(node) {
            tracing::warn!(
                node = node.id().get(),
                "focus request rejected because the node belongs to another manager"
            );
            return false;
        }
        if !self.is_eligible(node) {
            return false;
        }
        self.set_primary_focus(Some(Rc::clone(node)), cause);
        true
    }

    /// Whether a focus change is being published right now (a focus
    /// listener is running).
    pub(crate) fn is_notification_in_flight(&self) -> bool {
        self.notification_depth.get() > 0
    }

    /// What brought the primary focus where it is ([`FocusNode::focus_cause`]).
    pub(crate) fn primary_cause(&self) -> FocusCause {
        self.primary_cause.get()
    }

    /// Whether focus is currently shown ([`FocusNode::has_visible_focus`]).
    pub(crate) fn is_keyboard_modality(&self) -> bool {
        self.modality.get() == InputModality::Keyboard
    }

    /// A pointer was pressed in this presentation: focus it moves is not
    /// shown until a key, traversal or assistive technology moves or uses
    /// focus again. The primary node's listeners hear the change.
    pub fn note_pointer_input(&self) {
        self.interrupt_tap();
        self.set_modality(InputModality::Pointer);
    }

    /// The pointer did something a held key may go with, as a wheel turned
    /// with Alt or a button let go: that key's release is no tap
    /// ([`Self::is_tap`]).
    pub fn interrupt_tap(&self) {
        drop(self.pressed_alone.take());
    }

    /// Whether `event` ends a tap of its key: the release of a key that was
    /// pressed with no other key held, while nothing was heard of another key,
    /// a pointer button or a wheel and the window stayed active. Asked as the
    /// release is dispatched and not after, it tells Alt pressed for its own
    /// sake, as Windows opens a menu bar by, from Alt held for something else.
    #[must_use]
    pub fn is_tap(&self, event: &KeyEvent) -> bool {
        event.state == KeyState::Up && *self.pressed_alone.borrow() == Some(KeyId::of(event))
    }

    /// Note what `event` means for the tap under way.
    fn follow_tap(&self, id: &KeyId, event: &KeyEvent) {
        let alone = match event.state {
            KeyState::Down(KeyPress::AutoRepeat)
                if self.pressed_alone.borrow().as_ref() == Some(id) =>
            {
                return;
            }
            // Of a chord the system or another program took, only the
            // other key's release comes.
            KeyState::Up if self.is_tap(event) => return,
            // A repeat of another key: held since before, in another window perhaps.
            KeyState::Up | KeyState::Down(KeyPress::AutoRepeat) => false,
            KeyState::Down(KeyPress::First | KeyPress::Unpaired) => {
                // A modifier's own key-down may count itself.
                let with_another = [
                    (Modifiers::ALT, NamedKey::Alt),
                    (Modifiers::ALT_GRAPH, NamedKey::AltGraph),
                    (Modifiers::CONTROL, NamedKey::Control),
                    (Modifiers::META, NamedKey::Meta),
                    (Modifiers::SHIFT, NamedKey::Shift),
                ]
                .into_iter()
                .any(|(held, own)| event.modifiers.contains(held) && event.key != Key::Named(own));
                !with_another
                    && !self.key_ledger.borrow().holds_another(id)
                    && !key_ledger::is_ime_event(event)
            }
        };
        drop(self.pressed_alone.replace(alone.then(|| id.clone())));
    }

    /// Forget which keys are held, for when the window loses activation:
    /// their releases go elsewhere, and a key pressed again after
    /// reactivation starts fresh. The path that heard each held key's press
    /// is told the key was cancelled ([`FocusNode::register_on_key_cancel`]).
    pub fn forget_pressed_keys(&self) {
        if self.closed.get() {
            return;
        }
        self.interrupt_tap();
        let presses = self.key_ledger.borrow_mut().forget();
        self.cancel_presses(presses);
    }

    fn set_modality(&self, modality: InputModality) {
        if self.closed.get() || self.modality.get() == modality {
            return;
        }
        if self.primary_focus().is_none() {
            self.modality.set(modality);
            return;
        }
        let mut round = self.focus_round();
        self.set_modality_in_round(modality, &mut round);
        if self.notification_depth.get() == 0 {
            self.drain_pending_focus_transitions(false, &mut round);
        }
        round.finish();
    }

    fn set_modality_in_round(&self, modality: InputModality, round: &mut PanicRecovery) {
        if self.closed.get() || self.modality.replace(modality) == modality {
            return;
        }
        let Some(primary) = self.primary_focus() else {
            return;
        };
        let _guard = NotificationDepthGuard::enter(&self.notification_depth);
        let failure_guard = self.notification_failure_scope(round.has_failure());
        primary.notify_listeners_in_round(&mut round.scope());
        failure_guard.preserve(round.has_failure());
        round.retire(primary);
    }

    /// Record that a removal took the primary focus out of the tree. The
    /// first marker of a frame stands; nothing is published here.
    pub(super) fn record_orphan(&self, marker: OrphanMarker) {
        let mut orphan = self.orphan.borrow_mut();
        if orphan.is_none() {
            *orphan = Some(marker);
        }
    }

    /// Whether a removal left the primary focus on a node that is no longer
    /// in the tree, for [`Self::settle_orphaned_focus`] to move. A runtime
    /// that has already settled once in a frame schedules the next frame
    /// while this holds, so the focus does not stay on the removed node until
    /// something else asks for one.
    #[must_use]
    pub fn has_orphaned_focus(&self) -> bool {
        self.orphan.borrow().is_some()
    }

    /// Move focus off a node that a removal took out of the tree, publishing
    /// one edge from it to its successor.
    ///
    /// A removal does not publish anything itself: it happens while widgets
    /// are being disposed, where no listener may run. The runtime calls this
    /// once per frame after build and layout; any focus operation (a key,
    /// traversal, an explicit request) settles first as well, and an explicit
    /// request or [`Self::unfocus`] replaces the successor.
    ///
    /// The successor is, in order: the removed node itself if it was put back
    /// in the tree; the entry of the traversal unit that contained it; the
    /// next Tab candidate after it in its scope, in tree order, else that
    /// scope's first; when the scope itself went, what the nearest surviving
    /// enclosing scope remembers, else its first candidate. Focus is never
    /// parked on a scope here: only when no candidate remains does it become
    /// `None`.
    pub fn settle_orphaned_focus(&self) {
        if self.closed.get() {
            return;
        }
        let Some(marker) = self.orphan.borrow_mut().take() else {
            return;
        };
        let Some(orphan) = self.primary_focus() else {
            return;
        };
        if self.is_eligible(&orphan) {
            // Put back, under other ancestors perhaps. Drop our local handle
            // first so `primary_moved_in_tree` owns the final retirement if a
            // listener detaches and drops `orphan`.
            drop(orphan);
            self.primary_moved_in_tree();
            return;
        }
        let transitions = self.transitions();
        let can_settle = || {
            !self.closed.get()
                && self.transitions() == transitions
                && self
                    .primary_focus()
                    .is_some_and(|primary| Rc::ptr_eq(&primary, &orphan))
        };
        let mut failure = FocusClosePanic::for_rejection(self.notification_failure_mode());
        let guard = self.notification_failure_scope(failure.preserving());
        let settled = if let Some(unit) = marker.unit().filter(|unit| self.is_eligible(unit)) {
            let target = unit.entry_target(&mut failure);
            guard.preserve(failure.preserving());
            let settled = can_settle()
                && failure
                    .invoke(|| self.request_focus(&target, FocusCause::Programmatic))
                    .unwrap_or(false);
            guard.preserve(failure.preserving());
            failure.retire(target);
            guard.preserve(failure.preserving());
            failure.retire(unit);
            guard.preserve(failure.preserving());
            settled
        } else {
            // The removed node's own scope continues after it; an enclosing
            // scope whose child scope went restores what it remembers. Neither
            // parks the focus on a scope with no candidate.
            let successor = match marker.surviving_scope() {
                Some((scope, true)) => {
                    let scope_id = scope.as_focus_node().id();
                    let candidate = marker.successor_in(&scope).or_else(|| {
                        let order = failure.invoke(|| scope.sorted_traversal_order(None));
                        guard.preserve(failure.preserving());
                        let mut chosen = None;
                        for node in order.into_iter().flatten() {
                            if chosen.is_none()
                                && self.is_eligible(&node)
                                && !node.is_scope()
                                && !node.skip_traversal()
                                && node.ancestors().any(|parent| parent.id() == scope_id)
                            {
                                chosen = Some(node);
                            } else {
                                failure.retire(node);
                                guard.preserve(failure.preserving());
                            }
                        }
                        chosen
                    });
                    failure.retire(scope);
                    guard.preserve(failure.preserving());
                    candidate
                }
                Some((scope, false)) => {
                    let scope_id = scope.as_focus_node().id();
                    let raw = failure.invoke(|| scope.preferred_first_focus()).flatten();
                    guard.preserve(failure.preserving());
                    let candidate = match raw {
                        Some(node)
                            if self.is_eligible(&node)
                                && node.ancestors().any(|parent| parent.id() == scope_id) =>
                        {
                            Some(node)
                        }
                        other => {
                            failure.retire(other);
                            guard.preserve(failure.preserving());
                            None
                        }
                    };
                    failure.retire(scope);
                    guard.preserve(failure.preserving());
                    candidate
                }
                None => None,
            };
            successor.is_some_and(|successor| {
                let target = if can_settle() {
                    Some(successor.entry_target(&mut failure))
                } else {
                    None
                };
                guard.preserve(failure.preserving());
                let settled = target.as_ref().is_some_and(|target| {
                    can_settle()
                        && failure
                            .invoke(|| self.request_focus(target, FocusCause::Programmatic))
                            .unwrap_or(false)
                });
                guard.preserve(failure.preserving());
                failure.retire(target);
                guard.preserve(failure.preserving());
                failure.retire(successor);
                guard.preserve(failure.preserving());
                settled
            })
        };
        if !settled && can_settle() {
            let _ = failure.invoke(|| self.set_primary_focus(None, FocusCause::Programmatic));
            guard.preserve(failure.preserving());
        }
        failure.retire(orphan);
        drop(guard);
        failure.finish();
    }

    /// Whether `node` is currently attached under this manager's tree and
    /// still bound to it (not, for instance, reparented under a different
    /// manager after this manager last saw it).
    fn owns(&self, node: &Rc<FocusNode>) -> bool {
        node.manager()
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), self))
    }

    /// Whether `node` may become primary focus on this manager right now.
    ///
    /// The single source of truth for that question: [`Self::request_focus`]
    /// calls it directly (after its own `owns` check, evaluated first only
    /// so a foreign-manager rejection gets its own distinct warning — see
    /// that method), and [`Self::drain_pending_focus_transitions`] calls it
    /// again immediately before a queued transition is applied, since the
    /// world can change while a request waits in the queue — a reentrant
    /// listener earlier in the same chain can detach `node`, flip its
    /// [`FocusNode::can_request_focus`], or reparent it under a different
    /// manager before its turn comes, and a stale queued target must be
    /// skipped rather than committed.
    fn is_eligible(&self, node: &Rc<FocusNode>) -> bool {
        !self.closed.get() && node.is_attached() && node.can_request_focus() && self.owns(node)
    }

    /// Request that `node` (or `None` for [`Self::unfocus`]) become the
    /// committed primary focus.
    ///
    /// Queues the request instead of applying it when a notification is
    /// already in flight — see the type-level ordering contract.
    fn set_primary_focus(&self, node: Option<Rc<FocusNode>>, cause: FocusCause) {
        if self.notification_depth.get() > 0 {
            self.pending_focus_transitions
                .borrow_mut()
                .push_back((node, cause));
            return;
        }
        let mut round = self.focus_round();
        let resumed_first_focus = self.apply_focus_transition(node, cause, &mut round);
        self.drain_pending_focus_transitions(resumed_first_focus, &mut round);
        round.finish();
    }

    /// Commit one focus transition and publish it.
    ///
    /// A no-op if `node` is already the committed primary. Otherwise
    /// commits, refreshes focus history, then notifies focus-tree nodes
    /// and manager listeners with `notification_depth` held above zero
    /// (via [`NotificationDepthGuard`]) so a reentrant
    /// `request_focus`/`unfocus` queues instead of applying inline. The
    /// caller is responsible for draining `pending_focus_transitions` once
    /// this returns at depth zero.
    ///
    /// Returns `true` when the transition resumed a scope waiting for its
    /// first focus from `FirstFocus::Left`.
    fn apply_focus_transition(
        &self,
        node: Option<Rc<FocusNode>>,
        cause: FocusCause,
        round: &mut PanicRecovery,
    ) -> bool {
        let shows_focus = cause.is_traversal() || cause == FocusCause::Assistive;
        let unchanged =
            Self::focus_identity_eq(self.primary_focus.borrow().as_ref(), node.as_ref());
        if unchanged {
            round.retire(node);
            // Tab wrapping back onto the only candidate still shows it.
            if shows_focus {
                self.primary_cause.set(cause);
                self.set_modality_in_round(InputModality::Keyboard, round);
            }
            return false;
        }
        // Any committed transition replaces the successor of an orphan.
        self.orphan.borrow_mut().take();
        if shows_focus {
            self.modality.set(InputModality::Keyboard);
        }
        self.primary_cause.set(cause);
        if cause.is_traversal() {
            self.traversal_transitions.set(
                self.traversal_transitions
                    .get()
                    .checked_add(1)
                    .expect("BUG: fewer than 2^64 traversal transitions per manager"),
            );
        }
        self.count_transition();
        let previous = std::mem::replace(&mut *self.primary_focus.borrow_mut(), node.clone());
        // A scope the focus leaves while it waits for its first: what it shows later does not take
        // the focus back. One that is barred or removed was not left, and waits on.
        if let Some(left) = previous.as_ref().filter(|left| self.is_eligible(left))
            && let Some(scope) = left.as_scope()
        {
            scope.leave_first_focus();
        }
        let resumed_first_focus = node
            .as_ref()
            .and_then(|node| node.as_scope())
            .is_some_and(|scope| scope.resume_first_focus());
        let (mut previous_path, _) = self.retell_path();
        if let Some(previous) = &previous {
            previous_path.retain(|told| !Rc::ptr_eq(told, previous));
        }

        if let Some(node) = &node {
            Self::refresh_focus_history(node);
            if !matches!(cause, FocusCause::Programmatic | FocusCause::Press) {
                for scope in node.ancestors().filter_map(|ancestor| ancestor.as_scope()) {
                    scope.take_provisional_first_focus();
                }
            }
        }

        let _guard = NotificationDepthGuard::enter(&self.notification_depth);
        let failure_guard = self.notification_failure_scope(round.has_failure());
        round.run(|| {
            tracing::trace!(
                previous = ?previous.as_ref().map(|node| node.id().get()),
                new = ?node.as_ref().map(|node| node.id().get()),
                "focus changed"
            );
        });
        failure_guard.preserve(round.has_failure());
        Self::notify_focus_nodes(previous.as_ref(), previous_path, node.as_ref(), round);
        self.notify_listeners(previous, node, round);
        resumed_first_focus
    }

    /// Record the primary focus and its ancestors as told, answering the path told before, as far
    /// as it is still alive, and this one.
    fn retell_path(&self) -> (FocusPath, FocusPath) {
        let primary = self.primary_focus();
        let current: FocusPath = primary
            .iter()
            .flat_map(|primary| std::iter::once(Rc::clone(primary)).chain(primary.ancestors()))
            .collect();
        let path = current.iter().map(Rc::downgrade).collect();
        let told = std::mem::replace(&mut *self.told_path.borrow_mut(), path);
        (told.iter().filter_map(Weak::upgrade).collect(), current)
    }

    /// The primary focus is another node, or none, from here on ([`Self::transitions`]).
    fn count_transition(&self) {
        self.transitions.set(
            self.transitions
                .get()
                .checked_add(1)
                .expect("BUG: fewer than 2^64 focus transitions per manager"),
        );
    }

    /// Whether `a` and `b` name the identical focus node (or both `None`).
    fn focus_identity_eq(a: Option<&Rc<FocusNode>>, b: Option<&Rc<FocusNode>>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }

    /// Apply every focus transition queued by a reentrant listener, in the
    /// order it was requested, until the queue is empty, the manager
    /// closes, or [`Self::REENTRANT_FOCUS_DRAIN_BUDGET`] is exhausted.
    ///
    /// Each dequeued `Some(node)` is re-validated with [`Self::is_eligible`]
    /// before it is applied — the world can change between when a
    /// reentrant listener queued it and when its turn comes — and skipped
    /// with a `tracing::trace!` if the target is no longer eligible. A
    /// dequeued `None` ([`Self::unfocus`]) is always eligible. Neither an
    /// eligibility skip nor a same-identity no-op counts against the drain
    /// budget: it bounds applications, not queue pops.
    fn drain_pending_focus_transitions(
        &self,
        mut resumed_first_focus: bool,
        round: &mut PanicRecovery,
    ) {
        let mut applied = 0usize;
        loop {
            // The latch re-derives each iteration, so an admission made in
            // this iteration reads the round's failure state as of its start.
            let _failure_guard = self.notification_round_guard(round);
            if self.closed.get() {
                let pending = std::mem::take(&mut *self.pending_focus_transitions.borrow_mut());
                for (node, _) in pending {
                    round.retire(node);
                }
                return;
            }
            let Some((node, cause)) = self.pending_focus_transitions.borrow_mut().pop_front()
            else {
                if !resumed_first_focus || applied >= Self::REENTRANT_FOCUS_DRAIN_BUDGET {
                    return;
                }
                resumed_first_focus = false;
                let awaited = self.primary_focus().filter(|primary| {
                    primary
                        .as_scope()
                        .is_some_and(|scope| scope.has_awaited_first_focus())
                        && self.is_eligible(primary)
                });
                let Some(primary) = awaited else {
                    return;
                };
                {
                    let _guard = NotificationDepthGuard::enter(&self.notification_depth);
                    let failure_guard = self.notification_failure_scope(round.has_failure());
                    if let Some(scope) = primary.as_scope() {
                        round.run(|| scope.fulfill_pending_first_focus());
                        failure_guard.preserve(round.has_failure());
                        round.retire(scope);
                        failure_guard.preserve(round.has_failure());
                    }
                    round.retire(primary);
                }
                if self.pending_focus_transitions.borrow().is_empty() {
                    return;
                }
                continue;
            };
            if let Some(target) = &node
                && !self.is_eligible(target)
            {
                round.run(|| {
                    tracing::trace!(
                        node = target.id().get(),
                        "skipping a queued focus transition whose target is no longer eligible"
                    );
                });
                round.retire(node);
                continue;
            }
            let same_identity =
                Self::focus_identity_eq(self.primary_focus.borrow().as_ref(), node.as_ref());
            let flips_modality = same_identity
                && (cause.is_traversal() || cause == FocusCause::Assistive)
                && node.is_some()
                && self.modality.get() != InputModality::Keyboard;
            if same_identity && !flips_modality {
                // Already the committed primary with no modality notification:
                // applying it is a pure no-op, so it never counts against the
                // drain budget.
                self.apply_focus_transition(node, cause, round);
                continue;
            }
            applied += 1;
            if applied > Self::REENTRANT_FOCUS_DRAIN_BUDGET {
                // `node` (the one that tripped the budget) plus whatever is
                // still queued behind it are both dropped below — count
                // both, so the warning is the one piece of evidence a
                // ping-pong author will ever see for this drop.
                let pending = std::mem::take(&mut *self.pending_focus_transitions.borrow_mut());
                let dropped = 1 + pending.len();
                round.run(|| {
                    tracing::warn!(
                        budget = Self::REENTRANT_FOCUS_DRAIN_BUDGET,
                        last_requested = ?node.as_ref().map(|node| node.id().get()),
                        dropped_requests = dropped,
                        "reentrant focus requests exceeded the drain budget; \
                         dropping the rest of the queue"
                    );
                });
                round.retire(node);
                for (node, _) in pending {
                    round.retire(node);
                }
                return;
            }
            let resumed = self.apply_focus_transition(node, cause, round);
            if !same_identity {
                resumed_first_focus = resumed;
            }
        }
    }

    /// Clear an exact primary node without exposing a half-mutated tree to
    /// callbacks. [`Self::finish_node_replacement`] completes notification
    /// after the structural transaction is stable.
    pub(crate) fn clear_primary_for_node_replacement(&self, current: &Rc<FocusNode>) {
        let mut primary = self.primary_focus.borrow_mut();
        if primary
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, current))
        {
            primary.take();
            self.count_transition();
        }
    }

    /// Refresh focus history and deliver the deferred half of an atomic node
    /// replacement.
    ///
    /// Publishes `(previous_primary, current)` to manager listeners only
    /// when primary-focus identity actually changed across the
    /// replacement — a replacement that leaves primary on the same node
    /// (only its ancestry changed) is not a transition and publishes
    /// nothing; the affected ancestors' node-level listeners still fire
    /// via [`Self::tell_path_change`]. Runs that node notification
    /// with `notification_depth` held above zero (via
    /// [`NotificationDepthGuard`]), so a reentrant `request_focus`/`unfocus`
    /// from one of those listeners is queued and applied after this
    /// publication — see the type-level ordering contract.
    ///
    /// Its only caller, `FocusAttachment::replace_node`, refuses with
    /// `FocusTreeError::NotificationInFlight` before mutating anything while
    /// a notification is in flight, so this always enters at depth zero.
    /// Entering nested would publish this call's own edge ahead of the
    /// notification still in flight; there is nothing left to queue, since
    /// the replacement already cleared the primary structurally.
    pub(crate) fn finish_node_replacement(&self, previous_primary: Rc<FocusNode>) {
        assert_eq!(
            self.notification_depth.get(),
            0,
            "BUG: replace_node refuses before mutating while a notification is in flight"
        );

        let current = self.primary_focus();
        if let Some(primary) = &current {
            Self::refresh_focus_history(primary);
        }

        let mut round = Self::focus_round_seeded(self.close_mode.mode());
        {
            let _guard = NotificationDepthGuard::enter(&self.notification_depth);
            self.tell_path_change(&mut round);
            if !Self::focus_identity_eq(current.as_ref(), Some(&previous_primary)) {
                self.notify_listeners(Some(previous_primary), current, &mut round);
            }
        }
        if self.notification_depth.get() == 0 {
            self.drain_pending_focus_transitions(false, &mut round);
        }
        round.finish();
    }

    /// The tree moved the primary focus below other ancestors: those it left and those it got hear
    /// of it. One that can no longer hold the focus there gives it up, and the ancestors it would
    /// have got hear nothing.
    pub(super) fn primary_moved_in_tree(&self) {
        let Some(primary) = self.primary_focus() else {
            return;
        };
        if !primary.can_request_focus() {
            self.unfocus();
            return;
        }
        Self::refresh_focus_history(&primary);
        let mut round = self.focus_round();
        {
            let _guard = NotificationDepthGuard::enter(&self.notification_depth);
            self.tell_path_change(&mut round);
        }
        if self.notification_depth.get() == 0 {
            self.drain_pending_focus_transitions(false, &mut round);
        }
        round.retire(primary);
        round.finish();
    }

    /// Release primary focus.
    ///
    /// Subject to the same reentrant-queueing contract as `request_focus`
    /// when called from inside a focus-change listener: queued and applied
    /// after the in-flight notification finishes rather than recursing.
    pub fn unfocus(&self) {
        if !self.closed.get() {
            self.set_primary_focus(None, FocusCause::Programmatic);
        }
    }

    /// Register a focus or focused-ancestry change listener.
    ///
    /// The callback receives `(previous, new)` in the order transitions
    /// are committed; the manager's listener channel delivers it by
    /// reference and clones the pair per listener, exactly as the id form
    /// delivered by value. A reentrant `request_focus`/`unfocus` made from
    /// inside a callback is applied only after every currently in-flight
    /// notification finishes publishing, so `new` from one call this
    /// listener observes is always `previous` on the next — no listener
    /// ever sees a destination that a later, already-applied transition
    /// has superseded. Dropping the subscription withdraws the listener.
    pub fn listen(
        &self,
        listener: impl Fn(Option<Rc<FocusNode>>, Option<Rc<FocusNode>>) + 'static,
    ) -> Subscription {
        if self.closed.get() {
            let mut failure = FocusClosePanic::for_rejection(self.close_mode.mode());
            failure.retire(listener);
            failure.finish();
            return Subscription::inert();
        }
        self.listeners.listen_with_recovery(Rc::new(
            move |change: &FocusChange, _recovery: &mut RecoveryScope<'_>| {
                listener(change.0.clone(), change.1.clone());
            },
        ))
    }

    /// Number of registered listeners.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn listener_count(&self) -> usize {
        self.listeners.len()
    }

    fn notify_listeners(
        &self,
        previous: Option<Rc<FocusNode>>,
        new: Option<Rc<FocusNode>>,
        round: &mut PanicRecovery,
    ) {
        let failure_guard = self.notification_failure_scope(round.has_failure());
        if self.listeners.is_disposed() {
            // A close that landed mid-round (a listener closed the manager
            // inside its own notification) leaves the channel disposed —
            // callers after that point hear nothing, exactly as the emptied
            // id ledger silenced them.
            return;
        }
        // The manager's listener channel snapshots its membership, so a
        // listener removed by an earlier one in this same dispatch (itself
        // included) is never called.
        self.listeners.notify_with_recovery_watched(
            &(previous, new),
            &mut round.scope(),
            &|recovery| {
                failure_guard.preserve(recovery.has_failure());
            },
        );
    }

    fn notify_focus_nodes(
        previous: Option<&Rc<FocusNode>>,
        mut previous_path: FocusPath,
        new: Option<&Rc<FocusNode>>,
        round: &mut PanicRecovery,
    ) {
        let mut new_path: FocusPath = new.into_iter().flat_map(|node| node.ancestors()).collect();
        // Ancestors above the lowest common ancestor remain focused across the
        // transition; popping the shared root suffix skips scanning them.
        while let (Some(a), Some(b)) = (previous_path.last(), new_path.last())
            && a.id() == b.id()
        {
            previous_path.pop();
            new_path.pop();
        }

        let mut changed: FocusPath = SmallVec::new();
        for node in &previous_path {
            let id = node.id();
            if !new_path.iter().any(|candidate| candidate.id() == id)
                && !changed.iter().any(|existing| existing.id() == id)
            {
                changed.push(Rc::clone(node));
            }
        }
        for node in &new_path {
            let id = node.id();
            if !previous_path.iter().any(|candidate| candidate.id() == id)
                && !changed.iter().any(|existing| existing.id() == id)
            {
                changed.push(Rc::clone(node));
            }
        }
        for endpoint in [previous, new].into_iter().flatten() {
            let id = endpoint.id();
            if !changed.iter().any(|existing| existing.id() == id) {
                changed.push(Rc::clone(endpoint));
            }
        }
        for node in changed {
            node.notify_listeners_in_round(&mut round.scope());
        }
    }

    /// Tell the ancestors the primary focus left or got since its path was last told: the tree
    /// moved under it, and it stayed where it is.
    fn tell_path_change(&self, round: &mut PanicRecovery) {
        let (previous, current) = self.retell_path();
        let missing_from = |path: &[Rc<FocusNode>], node: &Rc<FocusNode>| {
            !path.iter().any(|other| Rc::ptr_eq(other, node))
        };
        let left = previous.iter().filter(|node| missing_from(&current, node));
        let entered = current.iter().filter(|node| missing_from(&previous, node));
        for node in left.chain(entered) {
            node.notify_tree_change_in_round(&mut round.scope());
        }
    }

    /// Record the primary in each enclosing scope's history: the scope's own
    /// child path below it, lifted to the outermost traversal unit in
    /// between, so restoring a scope enters the unit.
    pub(crate) fn refresh_focus_history(primary: &Rc<FocusNode>) {
        let mut scope_focus = Rc::clone(primary);
        for ancestor in primary.ancestors() {
            if let Some(scope) = ancestor.as_scope() {
                scope.record_focus(&scope_focus);
                scope_focus = ancestor;
            } else if ancestor.is_traversal_unit() {
                scope_focus = ancestor;
            }
        }
    }

    /// Move focus forward in the primary node's enclosing traversal scope.
    pub fn focus_next(&self) -> bool {
        self.traverse(TraversalDirection::Forward)
    }

    /// Move focus backward in the primary node's enclosing traversal scope.
    pub fn focus_previous(&self) -> bool {
        self.traverse(TraversalDirection::Backward)
    }

    /// The nodes Tab visits from where the focus is, in the order it visits them: those of the
    /// primary node's enclosing traversal scope, of the root scope while nothing is focused. Links
    /// a node overrides its neighbours with are not followed. Empty once the owner is closed.
    pub fn traversal_order(&self) -> Vec<Rc<FocusNode>> {
        if self.closed.get() {
            return Vec::new();
        }
        let current = self.primary_focus().map(|node| node.traversal_unit());
        self.traversal_scope(current.as_ref())
            .sorted_traversal_order(None)
    }

    /// The scope Tab moves in from `current`, the traversal unit the focus is in.
    fn traversal_scope(&self, current: Option<&Rc<FocusNode>>) -> Rc<FocusScopeNode> {
        current
            .and_then(|unit| unit.as_scope().or_else(|| unit.enclosing_scope()))
            .unwrap_or_else(|| Rc::clone(&self.root_scope))
    }

    fn traverse(&self, direction: TraversalDirection) -> bool {
        if self.closed.get() {
            return false;
        }
        self.settle_orphaned_focus();
        if self.closed.get() {
            return false;
        }
        // Traversal moves between units: from inside one it continues after it.
        let current = self.primary_focus().map(|node| node.traversal_unit());
        let scope = self.traversal_scope(current.as_ref());
        // A scope may temporarily hold primary focus while an explicit
        // first-focus intent waits for its first eligible descendant. Treat
        // that parked scope like "no cursor" so Tab enters its descendants.
        let cursor = current
            .as_ref()
            .filter(|node| !Rc::ptr_eq(node, scope.as_focus_node()));
        let step = super::traversal::linear_step(self, cursor, &scope, direction);
        FocusScopeNode::perform_with_manager(self, step, direction)
    }

    /// Move focus geometrically within its policy group and scope boundaries.
    ///
    /// With nothing focused, or a scope holding primary focus while it waits
    /// for its first eligible descendant, there is no position to move from:
    /// the direction enters that scope (the root when nothing is focused) in
    /// traversal order, Down and Right at its first node and Up and Left at
    /// its last, so the first arrow or D-pad press brings focus in. A scope with nothing to enter
    /// does what its [`TraversalEdgeBehavior`](super::TraversalEdgeBehavior) says of its edge.
    pub fn focus_in_direction(&self, direction: super::FocusDirection) -> bool {
        use super::FocusDirection;
        if self.closed.get() {
            return false;
        }
        self.settle_orphaned_focus();
        if self.closed.get() {
            return false;
        }
        let order = match direction {
            FocusDirection::Down | FocusDirection::Right => TraversalDirection::Forward,
            FocusDirection::Up | FocusDirection::Left => TraversalDirection::Backward,
        };
        let primary = self.primary_focus();
        let parked = primary.as_ref().and_then(|node| node.as_scope());
        let Some(current) = primary.filter(|_| parked.is_none()) else {
            let scope = parked.unwrap_or_else(|| Rc::clone(&self.root_scope));
            let step = super::traversal::linear_step(self, None, &scope, order);
            return FocusScopeNode::perform_with_manager(self, step, order);
        };
        let mut failure = FocusClosePanic::for_rejection(self.close_mode.mode());
        let step = failure
            .invoke(|| super::traversal::directional_step(self, &current, direction))
            .unwrap_or_default();
        failure.retire(current);
        let step = failure.finish_with(step);
        FocusScopeNode::perform_with_manager(self, step, order)
    }

    /// Install a presentation-lived handler before the focus-tree walk.
    ///
    /// This registration stays installed until [`Self::clear_global_key_handlers`]
    /// or owner teardown. Independently mounted owners should instead retain a
    /// token from [`Self::register_global_key_handler`].
    ///
    /// A closed owner rejects incoming callback ownership. Healthy rejection
    /// runs its destructor outside internal borrows; rejection during an active
    /// unwind retains it to preserve the original failure.
    pub fn add_global_key_handler(&self, handler: KeyEventHandler) {
        if self.install_global_key_handler(handler)
            == Err(GlobalKeyRegistrationError::IdentityExhausted)
        {
            panic!("BUG: global key handler registrations exhausted");
        }
    }

    /// Register a global key handler owned by the returned scoped token.
    ///
    /// Rejection retires incoming callback ownership outside internal borrows;
    /// a hostile destructor can propagate its panic on healthy rejection.
    /// Closed owners and exhausted identities return an explicit error rather
    /// than an accepted token. Exhausted identities are permanently refused.
    pub fn register_global_key_handler(
        self: &Rc<Self>,
        handler: KeyEventHandler,
    ) -> Result<GlobalKeyRegistration, GlobalKeyRegistrationError> {
        let registration = self.install_global_key_handler(handler)?;
        Ok(GlobalKeyRegistration {
            owner: Rc::downgrade(self),
            registration,
        })
    }

    fn install_global_key_handler(
        &self,
        handler: KeyEventHandler,
    ) -> Result<u64, GlobalKeyRegistrationError> {
        let registration = self.next_global_key_handler.get();
        let error = if self.closed.get() {
            Some(GlobalKeyRegistrationError::OwnerClosed)
        } else if registration.checked_add(1).is_none() {
            Some(GlobalKeyRegistrationError::IdentityExhausted)
        } else {
            None
        };
        if let Some(error) = error {
            let mut failure = FocusClosePanic::for_rejection(self.notification_failure_mode());
            failure.retire(handler);
            failure.finish();
            return Err(error);
        }
        self.next_global_key_handler.set(registration + 1);
        self.global_key_handlers
            .borrow_mut()
            .push((registration, handler));
        Ok(registration)
    }

    fn remove_global_key_handler(&self, registration: u64) {
        let removed = {
            let mut handlers = self.global_key_handlers.borrow_mut();
            handlers
                .binary_search_by_key(&registration, |(id, _)| *id)
                .ok()
                .map(|index| handlers.remove(index))
        };
        let mut failure = FocusClosePanic::for_rejection(self.notification_failure_mode());
        if let Some((_, handler)) = removed {
            failure.retire(handler);
        }
        failure.finish();
    }

    /// Remove all global key handlers.
    pub fn clear_global_key_handlers(&self) {
        let handlers = std::mem::take(&mut *self.global_key_handlers.borrow_mut());
        let mut failure = FocusClosePanic::for_rejection(self.notification_failure_mode());
        for (_, handler) in handlers {
            failure.retire(handler);
        }
        failure.finish();
    }

    /// Dispatch a key event through global handlers, then focused leaf to root.
    ///
    /// Global handlers are snapshotted by registration. A handler removed
    /// before its turn is skipped even if a caller still retains its `Rc`, and
    /// so is one registered during this dispatch, even when it is the same
    /// `Rc` re-added; a snapshot registration that remains registered can
    /// still handle the key.
    /// `SkipRemainingHandlers` stops propagation while leaving the event's
    /// default action available; only `Handled` consumes it.
    ///
    /// Global handlers see every event. The focus walk then sees a key's
    /// repeats and release only while the traversal unit that had primary
    /// focus at its key-down still has it: Enter that opens a page does not
    /// repeat into the field the page focuses, and Space released after Tab
    /// moved focus activates nothing. Such a release reaches no key handler;
    /// instead every node on the path that heard the press, while it is still
    /// in this tree, is told the key was cancelled
    /// ([`FocusNode::register_on_key_cancel`]), so a keyboard scroll the
    /// press began still ends. A key-down that moved focus by
    /// traversal hands its repeats to the new unit, so a held Tab keeps
    /// moving. A key an input method was composing with, its repeats and
    /// release never reach the walk. A first key-down other than a modifier
    /// makes focus visible ([`FocusNode::has_visible_focus`]).
    pub fn dispatch_key_event(&self, event: &KeyEvent) -> KeyEventResult {
        /// Ends the tap `event` was as its dispatch does, by a panic too.
        struct TapEnds<'a>(&'a FocusManager, &'a KeyEvent);

        impl Drop for TapEnds<'_> {
            fn drop(&mut self) {
                if self.0.is_tap(self.1) {
                    self.0.interrupt_tap();
                }
            }
        }

        let _tap = TapEnds(self, event);
        self.dispatch_key(KeyId::of(event), event)
    }

    /// Deliver a pointer's back button (X1) going down or up as the
    /// `BrowserBack` key, the way [`Self::dispatch_key_event`] delivers a
    /// keyboard key.
    ///
    /// The event names no physical key ([`Code::Unidentified`]) and is held
    /// apart from every keyboard key, a keyboard's own Back key included:
    /// pressing and releasing the button neither ends nor is ended by a held
    /// keyboard key. It is a pointer press, so it does not make focus
    /// visible; the runtime reports the press through
    /// [`Self::note_pointer_input`] too.
    pub fn dispatch_pointer_back(&self, state: KeyState, time: EventTime) -> KeyEventResult {
        let event = KeyEvent::new(
            state,
            Key::Named(NamedKey::BrowserBack),
            Code::Unidentified,
            time,
        );
        self.dispatch_key(KeyId::PointerBack, &event)
    }

    fn dispatch_key(&self, id: KeyId, event: &KeyEvent) -> KeyEventResult {
        if self.closed.get() {
            return KeyEventResult::Ignored;
        }
        self.follow_tap(&id, event);
        self.settle_orphaned_focus();

        let registrations: SmallVec<[u64; 8]> = self
            .global_key_handlers
            .borrow()
            .iter()
            .map(|(registration, _)| *registration)
            .collect();
        for registration in registrations {
            if self.closed.get() {
                return KeyEventResult::Ignored;
            }
            let handler = {
                let handlers = self.global_key_handlers.borrow();
                handlers
                    .binary_search_by_key(&registration, |(live, _)| *live)
                    .ok()
                    .map(|index| Rc::clone(&handlers[index].1))
            };
            let Some(handler) = handler else {
                continue;
            };
            let mut failure = FocusClosePanic::for_rejection(self.notification_failure_mode());
            let failure_guard = self.notification_failure_scope(failure.preserving());
            let result = failure
                .invoke(|| handler(event))
                .unwrap_or(KeyEventResult::Ignored);
            failure_guard.preserve(failure.preserving());
            failure.retire(handler);
            failure.finish();
            if result != KeyEventResult::Ignored {
                tracing::trace!("key event handled by global focus handler");
                return result;
            }
        }

        // The ledger is updated before any handler runs and rebound after, so
        // a panicking handler leaves it describing the key-down it received.
        // Every handler this event reaches runs whatever an earlier one did;
        // the first failure propagates once they all have.
        let mut first = FirstPanic::new();
        let result = self.deliver_admitted_key(&id, event, &mut first);
        first.resume();
        result
    }

    /// Admit `event` to the key ledger and deliver what it admits.
    fn deliver_admitted_key(
        &self,
        id: &KeyId,
        event: &KeyEvent,
        first: &mut FirstPanic,
    ) -> KeyEventResult {
        let should_set_modality = matches!(
            event.state,
            KeyState::Down(KeyPress::First | KeyPress::Unpaired)
        ) && !key_ledger::is_ime_event(event)
            && *id != KeyId::PointerBack
            && !key_ledger::is_modifier(&event.key);
        let mut modality_updated = false;
        let admission = loop {
            if self.closed.get() {
                return KeyEventResult::Ignored;
            }
            let start = self.key_walk_start();
            let unit = Self::key_walk_unit(start.as_ref());
            let superseded = self
                .key_ledger
                .borrow_mut()
                .take_superseded(id, event, unit);
            if let Some(press) = superseded {
                // Drop `start` before running user callbacks so a listener that
                // detaches and drops external refs does not leave `start` as
                // the final uncontained drop on `continue`.
                drop(start);
                // The key's earlier press never had its release: its path is told
                // the key was cancelled before modality updates or the new press
                // is admitted, so the cancellation stays the first failure and
                // the new press belongs to wherever focus settles.
                let failure = caught(|| self.cancel_presses([press]));
                keep_first(first, failure, "key cancellation");
                continue;
            }
            if should_set_modality && !modality_updated {
                drop(start);
                modality_updated = true;
                let failure = caught(|| self.set_modality(InputModality::Keyboard));
                keep_first(first, failure, "input modality");
                // Modality listeners may move focus or close the manager; loop
                // back to recheck closed, supersede any prior press for the new
                // unit, and admit against the post-modality walk start.
                continue;
            }
            break self
                .key_ledger
                .borrow_mut()
                .admit(id.clone(), event, unit, start.as_ref());
        };
        match admission {
            Admission::Withheld => {
                let failure = caught(|| {
                    tracing::trace!("key event withheld: its key-down went elsewhere");
                });
                keep_first(first, failure, "key tracing");
                KeyEventResult::Ignored
            }
            Admission::Orphan => {
                // Pressed before this window had focus, or its host broke
                // `KeyEvent`'s contract and left the key-down held until the
                // next blur. Logged with the ledger let go: a subscriber may
                // call back into the manager.
                let failure = caught(|| {
                    tracing::warn!(
                        key = ?event.key,
                        "a key without a code was released with no key-down held for it"
                    );
                });
                keep_first(first, failure, "key tracing");
                KeyEventResult::Ignored
            }
            Admission::Cancelled(press) => {
                // Focus moved to another unit while the key was held: the
                // release is no key event here, and the press's path is told
                // its key was cancelled.
                let failure = caught(|| self.cancel_presses([press]));
                keep_first(first, failure, "key cancellation");
                KeyEventResult::Ignored
            }
            Admission::Press | Admission::Continuation => {
                // The ledger is updated before any handler runs and rebound
                // after, so a panicking handler leaves it describing the
                // key-down it received.
                let traversals = self.traversal_transitions.get();
                match catch(|| self.walk_key_event(event)) {
                    Ok(result) => {
                        if self.traversal_transitions.get() != traversals {
                            let start = self.key_walk_start();
                            let unit = Self::key_walk_unit(start.as_ref());
                            self.key_ledger
                                .borrow_mut()
                                .rebind(id, event, unit, start.as_ref());
                        }
                        result
                    }
                    Err(walked) => {
                        keep_first(first, walked, "key event");
                        KeyEventResult::Ignored
                    }
                }
            }
        }
    }

    /// The traversal unit that owns the key walk starting at `start`.
    fn key_walk_unit(start: Option<&Rc<FocusNode>>) -> Option<crate::ids::FocusNodeId> {
        start.map(|node| node.traversal_unit().id())
    }

    /// Where a key's walk starts: the primary focus, or the unfocused-key
    /// claim while nothing is focused.
    fn key_walk_start(&self) -> Option<Rc<FocusNode>> {
        self.primary_focus().or_else(|| self.unfocused_key_target())
    }

    /// Tell each press's path, the pressed node first, that its key was
    /// cancelled, while that node is still in this tree. Every handler runs
    /// even after one panics; the first panic propagates once all have run.
    fn cancel_presses(&self, presses: impl IntoIterator<Item = HeldPress>) {
        let mut first = FirstPanic::new();
        for press in presses {
            let Some(origin) = press.leaf.as_ref().and_then(Weak::upgrade) else {
                continue;
            };
            if !origin.is_attached() || !self.owns(&origin) {
                let drop_failure = caught(|| drop(origin));
                keep_first(&mut first, drop_failure, "key cancellation");
                continue;
            }
            let mut path: SmallVec<[Rc<FocusNode>; 8]> = SmallVec::new();
            path.push(Rc::clone(&origin));
            path.extend(origin.ancestors());
            drop(origin);
            for node in path {
                let failure = caught(|| node.handle_key_cancel(&press.event));
                keep_first(&mut first, failure, "key cancellation");
                let drop_failure = caught(|| drop(node));
                keep_first(&mut first, drop_failure, "key cancellation");
            }
        }
        first.resume();
    }

    fn walk_key_event(&self, event: &KeyEvent) -> KeyEventResult {
        let Some(focused) = self.key_walk_start() else {
            tracing::trace!("key event ignored because nothing is focused");
            return KeyEventResult::Ignored;
        };
        Self::walk_key_event_from(focused, event)
    }

    /// Offer `event` to `focused` and then its ancestors, until one handles it.
    fn walk_key_event_from(focused: Rc<FocusNode>, event: &KeyEvent) -> KeyEventResult {
        for node in std::iter::once(Rc::clone(&focused)).chain(focused.ancestors()) {
            match node.handle_key_event(event) {
                KeyEventResult::Ignored => {}
                KeyEventResult::Handled => {
                    tracing::trace!(node = node.id().get(), "key event handled");
                    return KeyEventResult::Handled;
                }
                KeyEventResult::SkipRemainingHandlers => {
                    tracing::trace!(
                        node = node.id().get(),
                        "key propagation stopped without consuming the event"
                    );
                    return KeyEventResult::SkipRemainingHandlers;
                }
            }
        }

        tracing::trace!("key event not handled");
        KeyEventResult::Ignored
    }

    /// Ask for keys to start their walk at `node` while nothing is focused.
    ///
    /// The walk normally starts at the primary focus. A window opened with
    /// nothing focused has none, so without a target every key is dropped —
    /// including the first Tab that would bring the focus in. FLUI's
    /// default bindings claim their own node here, so the walk
    /// reaches them and nothing about `primary_focus` changes.
    ///
    /// Claims nest: the newest one that is still alive, attached and owned by
    /// this manager is the target (`unfocused_key_target`), so a
    /// nested claimant going away hands the keys back to the one it covered.
    /// Held weakly: the node's owner decides its lifetime. Claiming a node
    /// again moves it to the top.
    pub fn claim_unfocused_keys(&self, node: &Rc<FocusNode>) {
        let mut claims = self.unfocused_key_claims.borrow_mut();
        claims.retain(|claim| claim.upgrade().is_some_and(|live| !Rc::ptr_eq(&live, node)));
        claims.push(Rc::downgrade(node));
    }

    /// Withdraw `node`'s claim, wherever it sits among the claims.
    pub fn release_unfocused_keys(&self, node: &Rc<FocusNode>) {
        self.unfocused_key_claims
            .borrow_mut()
            .retain(|claim| claim.upgrade().is_some_and(|live| !Rc::ptr_eq(&live, node)));
    }

    /// Where a key starts while nothing is focused: the newest claim whose
    /// node is alive, attached and owned by this manager. A node of another
    /// window's tree never qualifies, so a key cannot reach its handlers.
    #[must_use]
    pub(crate) fn unfocused_key_target(&self) -> Option<Rc<FocusNode>> {
        self.unfocused_key_claims
            .borrow()
            .iter()
            .rev()
            .filter_map(Weak::upgrade)
            .find(|node| node.is_attached() && self.owns(node))
    }

    /// Deterministically retire this focus owner.
    ///
    /// Closing is idempotent. It sends the final focus-loss notification,
    /// clears manager and node callbacks, and tombstones every owned node.
    /// Tombstoned nodes cannot later attach to a different manager.
    /// The complete tree is detached and its key, geometry, context and policy
    /// ownership moved out before final listeners run. Listener removal still
    /// takes effect during that final delivery; registration on a closed owner
    /// is inert. Each outgoing capture is destroyed exactly once. After the
    /// first failure, remaining notifications are skipped and later captures
    /// are destroyed under containment, their failures discarded.
    ///
    /// The first panic propagates after the terminal state is committed. During
    /// an already active unwind, notifications are skipped and outgoing captures
    /// are destroyed under containment so the outer failure remains
    /// authoritative. A destructor that panics while it is itself unwinding
    /// aborts, as in std (ADR-0281).
    ///
    /// Primary focus is always cleared to `None`, even when `close` runs
    /// reentrantly from inside a focus-change listener — unlike
    /// `request_focus`/[`Self::unfocus`], `close` never takes the private
    /// notification-depth guard itself, so its healthy node-level notifications
    /// run immediately, nested inside whatever notification is already in
    /// flight. Notifications stop at the first failure and are omitted during
    /// an already-active unwind. Its
    /// *manager*-level publication is conditional: it fires `(previous,
    /// None)` to [`FocusChangeCallback`] listeners only when
    /// `notification_depth` reads zero (no outer notification is currently
    /// publishing), and is skipped — rather than interleaved out of order
    /// — otherwise. The net effect matches `request_focus`/`unfocus`'s
    /// ordering goal, reached here by omission instead of participation.
    /// Any request a reentrant listener queues afterward is dropped, never
    /// applied, once closed.
    pub fn close(&self) {
        self.close_with_mode(CloseMode::Ordinary);
    }

    pub(crate) fn close_tombstone(&self) -> CloseTombstone {
        self.close_mode.clone()
    }

    pub(crate) fn close_with_mode(&self, mode: CloseMode) {
        let mode = if self.notification_failure_mode() == CloseMode::PreservingFailure {
            CloseMode::PreservingFailure
        } else {
            mode
        };
        // The close's custody is the foundation receipt: the tombstone keeps
        // its rejection policies through the flag bridge at this round's
        // tail, and `FocusClosePanic` stays out of the close round entirely.
        // A close that owes a failure — a preserving mode, itself inside an
        // unwind, or a tombstone a previous close left preserved — omits its
        // optional notifications and discards everything its retirement
        // catches behind the failure already owed.
        let tombstone = self.close_mode.clone();
        let preserving = mode == CloseMode::PreservingFailure
            || std::thread::panicking()
            || tombstone.preserved();
        if preserving {
            tombstone.preserve();
        }
        tombstone.enter_close();
        let mut round = Self::focus_round_seeded(if preserving {
            CloseMode::PreservingFailure
        } else {
            CloseMode::Ordinary
        });
        if self.retired.replace(true) {
            tombstone.exit_close();
            round.finish();
            return;
        }
        self.closed.set(true);
        self.orphan.borrow_mut().take();
        // The nodes are about to retire with their handlers: nothing is told.
        drop(self.key_ledger.borrow_mut().forget());
        let pending = std::mem::take(&mut *self.pending_focus_transitions.borrow_mut());
        let previous = self.primary_focus.borrow_mut().take();
        if previous.is_some() {
            self.count_transition();
        }
        // The ancestors that were told of the focus hear before the node that had it. A
        // parentless node (the root scope parked on itself) is never notified, as
        // `FocusNode::notify_listeners` never notifies it.
        let (mut notified, _) = self.retell_path();
        if previous.is_some() && !notified.is_empty() {
            notified.rotate_left(1);
        }
        notified.retain(|node| node.parent().is_some());
        let retired =
            FocusNode::close_owned_tree(self.root_scope.as_focus_node(), self.close_mode.clone());
        let global_handlers = std::mem::take(&mut *self.global_key_handlers.borrow_mut());

        if !preserving {
            for node in notified {
                node.notify_close_listeners(&tombstone, &mut round.scope());
                if round.has_failure() {
                    // The first caught notification failure turns the rest of
                    // the close preserving, exactly as the round it replaced
                    // did: later nodes and the manager's own listeners hear
                    // nothing more.
                    tombstone.preserve();
                    break;
                }
            }
            if previous.is_some() && self.notification_depth.get() == 0 && !round.has_failure() {
                // The manager's listeners hear `(previous, None)` — the final
                // commit of the presentation's teardown, delivered by the
                // channel's own snapshot-and-contain machinery. One that
                // fails turns the close preserving for those after it.
                self.listeners.notify_with_recovery_watched(
                    &(previous.clone(), None),
                    &mut round.scope(),
                    &|recovery| {
                        if recovery.has_failure() {
                            tombstone.preserve();
                        }
                    },
                );
            }
        }
        let listeners = self.listeners.dispose_and_take_callbacks();
        for listener in listeners {
            round.retire(listener);
        }
        // The first caught destructor failure preserves the tombstone at
        // once, so later outgoing captures' reentrant rejections read
        // preserving — the custody rule the close's own round decided.
        if round.has_failure() {
            tombstone.preserve();
        }
        for (_, handler) in global_handlers {
            round.retire(handler);
        }
        for node in retired {
            node.retire(&mut round.scope());
        }
        for (node, _) in pending {
            round.retire(node);
        }
        round.retire(previous);
        // The tombstone flags ahead of the resume, so a rejection after the
        // close reads preserving exactly as it did under the round; the
        // closing counter drops first, so nothing outside the close observes
        // a close in progress.
        tombstone.exit_close();
        if round.has_failure() {
            tombstone.preserve();
        }
        round.finish();
    }

    /// Refuse every later request without running user code; a later
    /// [`Self::close_with_mode`] still notifies and retires (ADR-0123).
    pub(crate) fn withdraw(&self) {
        self.closed.set(true);
    }

    /// Whether deterministic teardown has run.
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.closed.get()
    }
}

impl std::fmt::Debug for FocusManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusManager")
            .field("primary_focus", &self.primary_focus().map(|node| node.id()))
            .field("root_scope_id", &self.root_scope.id())
            .field("listener_count", &self.listeners.len())
            .field("closed", &self.closed.get())
            .finish_non_exhaustive()
    }
}

impl Drop for FocusManager {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use flui_foundation::geometry::Rect;

    use super::*;
    use crate::focus::focus_scope::{FocusDetachOutcome, RectOnly, TraversalEdgeBehavior};

    fn manager_with_nodes(count: usize) -> (Rc<FocusManager>, Vec<Rc<FocusNode>>) {
        let manager = FocusManager::new();
        let nodes: Vec<_> = (0..count)
            .map(|index| FocusNode::with_debug_label(format!("node-{index}")))
            .collect();
        for (index, node) in nodes.iter().enumerate() {
            node.set_rect(Rect::from_xywh(index as f64 * 20.0, 0.0, 10.0, 10.0));
            manager.root_scope().attach_node(node).unwrap();
        }
        (manager, nodes)
    }

    fn key_event() -> KeyEvent {
        use flui_platform::{
            EventTime,
            input::keyboard::{Code, Key, KeyPress, KeyState},
        };

        KeyEvent::new(
            KeyState::Down(KeyPress::First),
            Key::character("a"),
            Code::KeyA,
            EventTime::from_nanos(0),
        )
    }

    // Focus traversal matrix: key dispatch order, traversal policy, scope memory.
    #[test]
    fn focus_traversal_matrix() {
        let cases: &[(&str, fn())] = &[
            (
                "global_key_registration_exhaustion_keeps_existing_handlers",
                global_key_registration_exhaustion_keeps_existing_handlers,
            ),
            (
                "focus_node_identity_exhaustion_preserves_notifications",
                crate::focus::focus_scope::focus_node_identity_exhaustion_preserves_notifications,
            ),
            (
                "key_dispatch_walks_leaf_to_root_and_honors_skip",
                key_dispatch_walks_leaf_to_root_and_honors_skip,
            ),
            (
                "traversal_uses_policy_order_and_edge_behavior",
                traversal_uses_policy_order_and_edge_behavior,
            ),
            (
                "set_first_focus_restores_the_scopes_remembered_descendant",
                set_first_focus_restores_the_scopes_remembered_descendant,
            ),
        ];
        for &(name, case) in cases {
            if let Err(payload) = std::panic::catch_unwind(case) {
                eprintln!("matrix case `{name}` failed");
                std::panic::resume_unwind(payload);
            }
        }
    }

    fn global_key_registration_exhaustion_keeps_existing_handlers() {
        let manager = FocusManager::new();
        manager.next_global_key_handler.set(u64::MAX - 1);
        let last = manager
            .register_global_key_handler(Rc::new(|_| KeyEventResult::Handled))
            .expect("final available registration");
        for _ in 0..2 {
            assert!(matches!(
                manager.register_global_key_handler(Rc::new(|_| panic!(
                    "exhausted registration invoked"
                ))),
                Err(GlobalKeyRegistrationError::IdentityExhausted)
            ));
            assert_eq!(
                manager.dispatch_key_event(&key_event()),
                KeyEventResult::Handled
            );
        }
        drop(last);
        assert!(matches!(
            manager.register_global_key_handler(Rc::new(|_| KeyEventResult::Handled)),
            Err(GlobalKeyRegistrationError::IdentityExhausted)
        ));
        assert_eq!(
            manager.dispatch_key_event(&key_event()),
            KeyEventResult::Ignored
        );
    }

    fn key_dispatch_walks_leaf_to_root_and_honors_skip() {
        let manager = FocusManager::new();
        let parent = FocusNode::new();
        let child = FocusNode::new();
        manager.root_scope().attach_node(&parent).unwrap();
        parent.attach_node(&child).unwrap();

        let calls = Rc::new(RefCell::new(Vec::new()));
        let leaf_calls = Rc::clone(&calls);
        child.set_on_key_event(Rc::new(move |_| {
            leaf_calls.borrow_mut().push("leaf");
            KeyEventResult::Ignored
        }));
        let parent_calls = Rc::clone(&calls);
        parent.set_on_key_event(Rc::new(move |_| {
            parent_calls.borrow_mut().push("parent");
            KeyEventResult::Handled
        }));
        let _ = child.request_focus();

        assert!(manager.dispatch_key_event(&key_event()).is_handled());
        assert_eq!(calls.borrow().as_slice(), &["leaf", "parent"]);

        child.set_on_key_event(Rc::new(|_| KeyEventResult::SkipRemainingHandlers));
        calls.borrow_mut().clear();
        assert_eq!(
            manager.dispatch_key_event(&key_event()),
            KeyEventResult::SkipRemainingHandlers
        );
        assert!(calls.borrow().is_empty());

        manager.add_global_key_handler(Rc::new(|_| KeyEventResult::SkipRemainingHandlers));
        child.set_on_key_event(Rc::new(|_| {
            panic!("global stop must precede the focused walk")
        }));
        assert_eq!(
            manager.dispatch_key_event(&key_event()),
            KeyEventResult::SkipRemainingHandlers
        );
    }

    fn traversal_uses_policy_order_and_edge_behavior() {
        let (manager, nodes) = manager_with_nodes(2);
        assert!(manager.focus_next());
        assert!(Rc::ptr_eq(
            manager.primary_focus().as_ref().unwrap(),
            &nodes[0]
        ));
        assert!(manager.focus_next());
        assert!(Rc::ptr_eq(
            manager.primary_focus().as_ref().unwrap(),
            &nodes[1]
        ));

        manager
            .root_scope()
            .set_traversal_edge_behavior(TraversalEdgeBehavior::Stop);
        assert!(!manager.focus_next());
        assert!(Rc::ptr_eq(
            manager.primary_focus().as_ref().unwrap(),
            &nodes[1]
        ));
    }

    fn set_first_focus_restores_the_scopes_remembered_descendant() {
        let manager = FocusManager::new();
        let scope = FocusScopeNode::with_debug_label("route");
        let scope_attachment = manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .unwrap();
        let first = FocusNode::with_debug_label("first");
        let second = FocusNode::with_debug_label("second");
        scope.attach_node(&first).unwrap();
        scope.attach_node(&second).unwrap();

        let _ = second.request_focus();
        manager.unfocus();

        assert!(scope.set_first_focus());
        assert!(
            second.has_primary_focus(),
            "route reactivation restores focus history before policy order"
        );

        assert_eq!(scope_attachment.detach(), FocusDetachOutcome::Detached);
        assert!(
            scope.set_first_focus(),
            "a detached scope queues its remembered descendant"
        );
        manager
            .root_scope()
            .attach_node(scope.as_focus_node())
            .unwrap();
        assert!(
            second.has_primary_focus(),
            "reattachment fulfills the remembered descendant request"
        );
    }

    // â”€â”€ Reentrant focus-notification ordering (issue #1040) â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€â”€
    //
    // `set_primary_focus` commits and publishes synchronously. A listener
    // that requests another focus change from inside that publication must
    // not see its request applied out of turn, and no manager listener may
    // ever observe a transition that a later, already-applied one has
    // superseded. These tests pin the ordering contract documented on
    // `FocusManager` and on `request_focus`/`unfocus`/`listen`.
    //
    // `tracing` capture for these tests goes through
    // `flui_testing::log_capture::capture`, race-free in a thread-parallel
    // test binary for the reason documented there — this crate sits below
    // `flui-testing` in the layer DAG for everything else, but keeps it as
    // a dev-dependency for exactly this.

    // Focus failure and reentrancy matrix: listener panics, bounded ping-pong,
    /// queued requests against detached targets or a closing manager, and reentrant
    /// requests during notification.
    #[test]
    fn focus_failure_and_reentrancy_matrix() {
        let cases: &[(&str, fn())] = &[
            (
                "closed_rejections_preserve_outer_failure_and_healthy_retirement",
                closed_rejections_preserve_outer_failure_and_healthy_retirement,
            ),
            (
                "close_retires_each_capture_and_preserves_first_failure",
                close_retires_each_capture_and_preserves_first_failure,
            ),
            (
                "close_commits_terminal_state_before_reentrant_callbacks",
                close_commits_terminal_state_before_reentrant_callbacks,
            ),
            (
                "global_key_dispatch_skips_removed_live_handlers_and_continues",
                global_key_dispatch_skips_removed_live_handlers_and_continues,
            ),
            (
                "close_does_not_notify_a_root_parked_on_itself",
                close_does_not_notify_a_root_parked_on_itself,
            ),
            (
                "listener_panic_does_not_leave_notification_depth_stuck",
                listener_panic_does_not_leave_notification_depth_stuck,
            ),
            (
                "ping_pong_listeners_are_bounded_and_warned",
                ping_pong_listeners_are_bounded_and_warned,
            ),
            (
                "queued_focus_target_detached_before_its_turn_is_skipped_not_applied",
                queued_focus_target_detached_before_its_turn_is_skipped_not_applied,
            ),
            (
                "queued_requests_are_dropped_when_the_manager_closes_mid_drain",
                queued_requests_are_dropped_when_the_manager_closes_mid_drain,
            ),
        ];
        for &(name, case) in cases {
            if let Err(payload) = std::panic::catch_unwind(case) {
                eprintln!("matrix case `{name}` failed");
                std::panic::resume_unwind(payload);
            }
        }
    }

    struct CloseCapture {
        label: &'static str,
        panic: bool,
        drops: Rc<RefCell<Vec<&'static str>>>,
        terminal: Rc<Cell<bool>>,
        node: Weak<FocusNode>,
    }

    impl Drop for CloseCapture {
        fn drop(&mut self) {
            let terminal = self.node.upgrade().is_none_or(|node| {
                !node.is_attached()
                    && matches!(
                        node.request_focus(),
                        crate::focus::FocusRequestOutcome::OwnerClosed
                    )
            });
            self.terminal.set(self.terminal.get() && terminal);
            self.drops.borrow_mut().push(self.label);
            if self.panic {
                std::panic::panic_any(self.label);
            }
        }
    }

    struct ClosingPolicy(CloseCapture);

    impl std::fmt::Debug for ClosingPolicy {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("ClosingPolicy")
        }
    }

    impl crate::focus::FocusTraversalPolicy for ClosingPolicy {
        fn order(&self, _: &mut [Rc<FocusNode>]) {
            let _ = &self.0;
        }
    }

    fn close_retires_each_capture_and_preserves_first_failure() {
        use crate::focus::{FocusRequestOutcome, ReadingOrderPolicy};
        use std::panic::{AssertUnwindSafe, catch_unwind};

        // Final notifications precede outgoing ownership retirement. Each
        // failure point runs alone, followed by chronological competition.
        let cases: &[(&[&str], Option<&str>, &str)] = &[
            (&[], Some("node callback"), "node callback"),
            (&[], Some("manager callback"), "manager callback"),
            (&["node listener"], None, "node listener"),
            (&["manager listener"], None, "manager listener"),
            (&["global handler"], None, "global handler"),
            (&["key handler"], None, "key handler"),
            (&["position"], None, "position"),
            (&["context"], None, "context"),
            (&["policy"], None, "policy"),
            (
                &["global handler", "context"],
                Some("node callback"),
                "node callback",
            ),
            (&["key handler", "position"], None, "key handler"),
            (
                &["manager listener", "global handler"],
                None,
                "manager listener",
            ),
        ];
        for &(panicking_drops, callback_failure, expected) in cases {
            let (manager, nodes) = manager_with_nodes(2);
            let _ = nodes[0].request_focus();
            let drops = Rc::new(RefCell::new(Vec::new()));
            let terminal = Rc::new(Cell::new(true));
            let capture = |label| CloseCapture {
                label,
                panic: panicking_drops.contains(&label),
                drops: Rc::clone(&drops),
                terminal: Rc::clone(&terminal),
                node: Rc::downgrade(&nodes[1]),
            };
            let owner = capture("node listener");
            let node_listener = nodes[0].listen(move || {
                let _ = &owner;
                assert!(callback_failure != Some("node callback"), "node callback");
            });
            let owner = capture("manager listener");
            let manager_listener = manager.listen(move |_, _| {
                let _ = &owner;
                assert!(
                    callback_failure != Some("manager callback"),
                    "manager callback"
                );
            });
            let owner = capture("global handler");
            manager.add_global_key_handler(Rc::new(move |_| {
                let _ = &owner;
                KeyEventResult::Ignored
            }));
            let owner = capture("key handler");
            let key_registration = nodes[1].register_on_key_event(Rc::new(move |_| {
                let _ = &owner;
                KeyEventResult::Handled
            }));
            let owner = capture("position");
            let rect_registration = nodes[1].register_position(Rc::new(RectOnly(move || {
                let _ = &owner;
                None
            })));
            let context_registration = nodes[1].register_context(Rc::new(capture("context")));
            manager
                .root_scope()
                .set_traversal_policy(Rc::new(ClosingPolicy(capture("policy"))));

            let outcome = catch_unwind(AssertUnwindSafe(|| manager.close()));
            let first = outcome.err().map(|payload| {
                let text =
                    flui_foundation::panic::payload_text(payload.as_ref()).map(str::to_owned);
                flui_foundation::panic::discard_payload(payload);
                text
            });
            let detached = nodes.iter().all(|node| !node.is_attached());
            let stale_tokens = !key_registration.is_current()
                && !rect_registration.is_current()
                && !context_registration.is_current();
            let cleared = nodes[1].context().is_none()
                && nodes[1].handle_key_event(&key_event()) == KeyEventResult::Ignored;

            // Safe negative control: if old close stopped early, release its
            // leftover captures separately before asserting the defect.
            let _ = catch_unwind(AssertUnwindSafe(|| drop(node_listener)));
            let _ = catch_unwind(AssertUnwindSafe(|| {
                drop(manager_listener);
            }));
            let _ = catch_unwind(AssertUnwindSafe(|| manager.clear_global_key_handlers()));
            let _ = catch_unwind(AssertUnwindSafe(|| nodes[1].clear_on_key_event()));
            let _ = catch_unwind(AssertUnwindSafe(|| nodes[1].clear_position()));
            let _ = catch_unwind(AssertUnwindSafe(|| {
                nodes[1].register_context(Rc::new(())).relinquish();
            }));
            let _ = catch_unwind(AssertUnwindSafe(|| {
                manager
                    .root_scope()
                    .set_traversal_policy(Rc::new(ReadingOrderPolicy));
            }));

            assert_eq!(
                first.flatten().as_deref(),
                Some(expected),
                "{panicking_drops:?}/{callback_failure:?}"
            );
            assert!(
                detached && cleared && stale_tokens,
                "complete terminal cleanup after {expected}"
            );
            assert!(
                terminal.get(),
                "every capture sees the complete closed tree after {expected}"
            );
            // Every capture is destroyed once, after a callback failure and
            // past a failing destructor alike (ADR-0281 §3).
            let mut destroyed = drops.borrow().clone();
            destroyed.sort_unstable();
            let mut all = [
                "node listener",
                "manager listener",
                "global handler",
                "key handler",
                "position",
                "context",
                "policy",
            ];
            all.sort_unstable();
            assert_eq!(destroyed, all, "every capture destroyed after {expected}");
            assert!(matches!(
                nodes[1].request_focus(),
                FocusRequestOutcome::OwnerClosed
            ));
            assert!(manager.root_scope().attach_node(&FocusNode::new()).is_err());
            assert!(!manager.dispatch_key_event(&key_event()).is_handled());
            manager.close();
        }
    }

    fn close_commits_terminal_state_before_reentrant_callbacks() {
        use crate::focus::FocusRequestOutcome;

        let (manager, nodes) = manager_with_nodes(2);
        let _ = nodes[0].request_focus();
        let other = Rc::clone(&nodes[1]);
        let owner = Rc::downgrade(&manager);
        let notified = Rc::new(Cell::new(false));
        let observed = Rc::clone(&notified);
        let _node_listening = nodes[0].listen(move || {
            let manager = owner.upgrade().expect("the caller retains the manager");
            assert!(manager.primary_focus().is_none());
            assert!(!other.is_attached());
            assert!(matches!(
                other.request_focus(),
                FocusRequestOutcome::OwnerClosed
            ));
            other.set_on_key_event(Rc::new(|_| panic!("closed node accepted a key handler")));
            other.register_context(Rc::new(())).relinquish();
            let _ = manager.listen(|_, _| panic!("closed owner accepted a listener"));
            manager
                .add_global_key_handler(Rc::new(|_| panic!("closed owner accepted a key handler")));
            manager.close();
            observed.set(true);
        });
        manager.close();
        assert!(notified.get());
        assert!(nodes[1].context().is_none());
        assert_eq!(
            nodes[1].handle_key_event(&key_event()),
            KeyEventResult::Ignored
        );
        assert!(!manager.dispatch_key_event(&key_event()).is_handled());
        assert_eq!(manager.listener_count(), 0);
    }

    fn close_does_not_notify_a_root_parked_on_itself() {
        let manager = FocusManager::new();
        let root = Rc::clone(manager.root_scope().as_focus_node());
        let _ = root.request_focus();
        assert!(
            manager
                .primary_focus()
                .is_some_and(|focused| Rc::ptr_eq(&focused, &root)),
            "the root scope parks primary focus on itself"
        );
        let notified = Rc::new(Cell::new(false));
        let observed = Rc::clone(&notified);
        let _root_listening = root.listen(move || observed.set(true));
        manager.close();
        assert!(!notified.get(), "a parentless root is never notified");
    }

    fn global_key_dispatch_skips_removed_live_handlers_and_continues() {
        let manager = FocusManager::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&calls);
        let later: KeyEventHandler = Rc::new(move |_| {
            recorded.borrow_mut().push("later healthy handler");
            KeyEventResult::Handled
        });
        let recorded = Rc::clone(&calls);
        let kept_removed: KeyEventHandler = Rc::new(move |_| {
            recorded.borrow_mut().push("removed handler");
            KeyEventResult::Ignored
        });
        let owner = Rc::downgrade(&manager);
        let surviving = Rc::clone(&later);
        let recorded = Rc::clone(&calls);
        manager.add_global_key_handler(Rc::new(move |_| {
            recorded.borrow_mut().push("removing handler");
            let owner = owner.upgrade().expect("the caller retains the manager");
            owner.clear_global_key_handlers();
            // Re-adding the same `Rc` is a new registration, which this
            // dispatch's snapshot does not name. The removed callback still
            // has an independent consumer-owned Rc below.
            owner.add_global_key_handler(Rc::clone(&surviving));
            KeyEventResult::Ignored
        }));
        manager.add_global_key_handler(Rc::clone(&kept_removed));
        manager.add_global_key_handler(later);

        assert!(!manager.dispatch_key_event(&key_event()).is_handled());
        assert_eq!(*calls.borrow(), ["removing handler"]);
        calls.borrow_mut().clear();
        assert!(manager.dispatch_key_event(&key_event()).is_handled());
        assert_eq!(*calls.borrow(), ["later healthy handler"]);
        drop(kept_removed);
        manager.close();
    }

    struct RejectedPolicy<T>(T);

    impl<T> std::fmt::Debug for RejectedPolicy<T> {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("RejectedPolicy")
        }
    }

    impl<T> crate::focus::FocusTraversalPolicy for RejectedPolicy<T> {
        fn order(&self, _: &mut [Rc<FocusNode>]) {
            panic!("closed scope accepted policy")
        }
    }

    fn reject_focus_capture<T: 'static>(
        manager: &Rc<FocusManager>,
        node: &Rc<FocusNode>,
        kind: usize,
        capture: T,
    ) {
        match kind {
            0 => manager.add_global_key_handler(Rc::new(move |_| {
                let _ = &capture;
                panic!("closed manager accepted global handler");
            })),
            1 => {
                let _listening = manager.listen(move |_, _| {
                    let _ = &capture;
                    panic!("closed manager accepted listener");
                });
            }
            2 => {
                let _listening = node.listen(move || {
                    let _ = &capture;
                    panic!("closed node accepted listener");
                });
            }
            3 => node.set_position(Rc::new(RectOnly(move || {
                let _ = &capture;
                panic!("closed node accepted rectangle provider");
            }))),
            4 => {
                assert!(!node.register_context(Rc::new(capture)).is_current());
            }
            5 => node.set_on_key_event(Rc::new(move |_| {
                let _ = &capture;
                panic!("closed node accepted key handler");
            })),
            6 => manager
                .root_scope()
                .set_traversal_policy(Rc::new(RejectedPolicy(capture))),
            _ => panic!("unknown rejection case"),
        }
    }

    struct RejectedCapture {
        owner: Weak<FocusManager>,
        node: Weak<FocusNode>,
        drops: Rc<Cell<usize>>,
        panic: bool,
    }

    impl Drop for RejectedCapture {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            let manager = self.owner.upgrade().expect("caller retains closed manager");
            let node = self.node.upgrade().expect("caller retains closed node");
            assert!(manager.is_closed());
            assert!(!node.is_attached());
            assert!(matches!(
                node.request_focus(),
                crate::focus::FocusRequestOutcome::OwnerClosed
            ));
            manager.add_global_key_handler(Rc::new(|_| panic!("reentry accepted handler")));
            node.clear_on_key_event();
            assert!(!self.panic, "first rejected capture retirement");
        }
    }

    fn closed_rejections_preserve_outer_failure_and_healthy_retirement() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        for kind in 0..7 {
            let (manager, nodes) = manager_with_nodes(1);
            manager.close();
            let drops = Rc::new(Cell::new(0));
            for panic in [false, true] {
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    reject_focus_capture(
                        &manager,
                        &nodes[0],
                        kind,
                        RejectedCapture {
                            owner: Rc::downgrade(&manager),
                            node: Rc::downgrade(&nodes[0]),
                            drops: Rc::clone(&drops),
                            panic,
                        },
                    );
                }));
                if panic {
                    let payload =
                        outcome.expect_err("ordinary rejected capture destruction propagates");
                    assert_eq!(
                        flui_foundation::panic::payload_text(payload.as_ref()),
                        Some("first rejected capture retirement")
                    );
                    flui_foundation::panic::discard_payload(payload);
                } else {
                    outcome.expect("healthy rejected capture destruction succeeds");
                }
            }
            assert_eq!(
                drops.get(),
                2,
                "healthy rejection destroys each incoming capture: {kind}"
            );
            assert!(!manager.dispatch_key_event(&key_event()).is_handled());
            assert!(nodes[0].context().is_none());
            reject_focus_capture(
                &manager,
                &nodes[0],
                kind,
                RejectedCapture {
                    owner: Rc::downgrade(&manager),
                    node: Rc::downgrade(&nodes[0]),
                    drops: Rc::clone(&drops),
                    panic: false,
                },
            );
            assert_eq!(
                drops.get(),
                3,
                "later healthy rejection resumes destruction: {kind}"
            );
            manager.close();
            // A different owner still accepts and delivers the next operation.
            let (healthy, healthy_nodes) = manager_with_nodes(1);
            let calls = Rc::new(Cell::new(0));
            let count = Rc::clone(&calls);
            healthy_nodes[0].set_on_key_event(Rc::new(move |_| {
                count.set(count.get() + 1);
                KeyEventResult::Handled
            }));
            let _ = healthy_nodes[0].request_focus();
            assert!(healthy.dispatch_key_event(&key_event()).is_handled());
            assert_eq!(calls.get(), 1);
        }
    }

    /// A queued transition's eligibility is checked again immediately
    /// before it is applied, not only when it was accepted: B's listener
    /// requests C, then detaches C before the outer notification finishes.
    /// The drain must skip the now-detached target rather than committing
    /// it as primary.
    fn queued_focus_target_detached_before_its_turn_is_skipped_not_applied() {
        let manager = FocusManager::new();
        let a = FocusNode::with_debug_label("a");
        manager.root_scope().attach_node(&a).unwrap();
        let b = FocusNode::with_debug_label("b");
        manager.root_scope().attach_node(&b).unwrap();
        let c = FocusNode::with_debug_label("c");
        let c_attachment = manager.root_scope().attach_node(&c).unwrap();
        let _ = a.request_focus();

        let edges = Rc::new(RefCell::new(Vec::new()));
        let edges_for_listener = Rc::clone(&edges);
        let _edges_listening = manager.listen(move |previous, current| {
            edges_for_listener.borrow_mut().push((
                previous.map(|node| node.id()),
                current.map(|node| node.id()),
            ));
        });

        let c_for_listener = Rc::clone(&c);
        let b_weak = Rc::downgrade(&b);
        let _b_listening = b.listen(move || {
            if b_weak.upgrade().unwrap().has_primary_focus() {
                let _ = c_for_listener.request_focus();
                let _ = c_attachment.detach();
            }
        });

        let _ = b.request_focus();

        assert!(
            b.has_primary_focus(),
            "the detached queued target must not become primary"
        );
        assert!(!c.is_attached());
        assert_eq!(
            edges.borrow().as_slice(),
            &[(Some(a.id()), Some(b.id()))],
            "a queued transition whose target detached before its turn runs must be \
             skipped entirely, publishing no (B, C) edge"
        );
    }

    /// A listener that panics mid-notification must not leave
    /// `notification_depth` stuck above zero: every later, healthy
    /// `request_focus` on this manager would otherwise queue silently and
    /// never apply, since nothing would ever bring the depth back to zero
    /// to drain it.
    fn listener_panic_does_not_leave_notification_depth_stuck() {
        let (manager, nodes) = manager_with_nodes(2);
        let _ = nodes[0].request_focus();

        let panicking_listener = nodes[0].listen(|| panic!("boom: listener under test panics"));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = nodes[1].request_focus();
        }));
        assert!(panicked.is_err(), "the listener panic must propagate");
        // Uninstall it: it would otherwise re-panic on every later
        // notification that touches node 0, including the manager's own
        // teardown at the end of this test — this test is about
        // `notification_depth` recovering from ONE panic, not about a
        // permanently misbehaving listener.
        panicking_listener.detach();

        let edges = Rc::new(RefCell::new(Vec::new()));
        let edges_for_listener = Rc::clone(&edges);
        let _edges_listening = manager.listen(move |previous, current| {
            edges_for_listener.borrow_mut().push((
                previous.map(|node| node.id()),
                current.map(|node| node.id()),
            ));
        });

        let _ = nodes[0].request_focus();

        assert!(
            nodes[0].has_primary_focus(),
            "a healthy call after a listener panic must apply immediately, not queue \
             forever behind a notification_depth stuck above zero"
        );
        assert_eq!(
            edges.borrow().as_slice(),
            &[(Some(nodes[1].id()), Some(nodes[0].id()))]
        );
    }

    /// Two listeners that keep redirecting focus to each other cannot spin
    /// the caller forever: FLUI applies transitions synchronously, so the
    /// drain is bounded at
    /// `FocusManager::REENTRANT_FOCUS_DRAIN_BUDGET` applications and warns
    /// once when it drops the rest.
    fn ping_pong_listeners_are_bounded_and_warned() {
        let (manager, nodes) = manager_with_nodes(2);

        let edges = Rc::new(RefCell::new(Vec::new()));
        let edges_for_listener = Rc::clone(&edges);
        let _edges_listening = manager.listen(move |previous, current| {
            edges_for_listener.borrow_mut().push((
                previous.map(|node| node.id()),
                current.map(|node| node.id()),
            ));
        });

        // Each listener re-requests the other node only while it is itself
        // the current primary, so every application enqueues exactly one
        // more — a clean, unbounded ping-pong rather than one that would
        // also waste applications re-requesting the already-current node.
        let target_of_0 = Rc::clone(&nodes[1]);
        let self_of_0 = Rc::downgrade(&nodes[0]);
        let listener_0 = nodes[0].listen(move || {
            if self_of_0.upgrade().unwrap().has_primary_focus() {
                let _ = target_of_0.request_focus();
            }
        });
        let target_of_1 = Rc::clone(&nodes[0]);
        let self_of_1 = Rc::downgrade(&nodes[1]);
        let listener_1 = nodes[1].listen(move || {
            if self_of_1.upgrade().unwrap().has_primary_focus() {
                let _ = target_of_1.request_focus();
            }
        });

        let ((), log) = flui_testing::log_capture::capture(|| {
            let _ = nodes[0].request_focus();
        });

        assert_eq!(
            edges.borrow().len(),
            FocusManager::REENTRANT_FOCUS_DRAIN_BUDGET + 1,
            "the initial (non-reentrant) transition plus one published edge \
             per budgeted drain application"
        );
        assert_eq!(
            log.count_containing("drain budget"),
            1,
            "the latched warning must fire exactly once, not once per dropped entry: {log}"
        );

        // The concrete node left focused after the drop must match the
        // last transition the drain actually committed, not a hardcoded
        // parity assumption — read it back from the same trace-level
        // "focus changed" events `apply_focus_transition` emits.
        let last_committed = log
            .records()
            .iter()
            .rev()
            .find(|record| record.message == "focus changed")
            .expect("the drain must have committed at least one transition");
        let expected_primary = last_committed
            .field("new")
            .expect("every \"focus changed\" event carries a `new` field")
            .to_owned();
        assert_eq!(
            format!("{:?}", manager.primary_focus().map(|node| node.id().get())),
            expected_primary,
            "the manager's committed primary must match the last transition actually \
             applied, not whatever the dropped queue tail would have produced"
        );

        // The budget resets per outermost call rather than leaking state
        // across calls: with the ping-pong wiring removed, a plain request
        // from outside now behaves like any other healthy transition —
        // applied immediately, publishing exactly one edge — proving the
        // manager was left fully functional after the bounded drop.
        listener_0.detach();
        listener_1.detach();
        edges.borrow_mut().clear();
        let settled = manager
            .primary_focus()
            .expect("a node is focused after the drop");
        let other = if Rc::ptr_eq(&settled, &nodes[0]) {
            Rc::clone(&nodes[1])
        } else {
            Rc::clone(&nodes[0])
        };

        let _ = other.request_focus();

        assert!(other.has_primary_focus());
        assert_eq!(
            edges.borrow().as_slice(),
            &[(Some(settled.id()), Some(other.id()))],
            "a healthy call after the bounded drop must apply as a single ordinary \
             transition, not still be primed to warn or queue from the earlier storm"
        );
    }

    /// Once the manager closes — even reentrantly, from inside a
    /// notification already in flight — no further manager-level
    /// publication happens and any request still queued by a reentrant
    /// listener is dropped rather than applied.
    fn queued_requests_are_dropped_when_the_manager_closes_mid_drain() {
        let (manager, nodes) = manager_with_nodes(3);
        let _ = nodes[0].request_focus();

        let edges = Rc::new(RefCell::new(Vec::new()));
        let edges_for_listener = Rc::clone(&edges);
        let _edges_listening = manager.listen(move |previous, current| {
            edges_for_listener.borrow_mut().push((
                previous.map(|node| node.id()),
                current.map(|node| node.id()),
            ));
        });

        let manager_for_listener = Rc::clone(&manager);
        let sibling = Rc::clone(&nodes[2]);
        let _edges_listening = nodes[1].listen(move || {
            manager_for_listener.close();
            let _ = sibling.request_focus();
        });

        let _ = nodes[1].request_focus();

        assert!(
            edges.borrow().is_empty(),
            "closing mid-notification drops every pending and in-flight publication"
        );
        assert!(manager.primary_focus().is_none());
        assert!(manager.is_closed());
    }

    #[test]
    fn closing_during_superseded_or_modality_leaves_key_ledger_empty() {
        let key_down = || {
            KeyEvent::new(
                KeyState::Down(KeyPress::First),
                Key::Named(NamedKey::Enter),
                Code::Enter,
                EventTime::from_nanos(0),
            )
        };

        // Case A: Closing inside `on_key_cancel` of a superseded press must not
        // admit a zombie press into `key_ledger` on the closed manager.
        {
            let (manager, nodes) = manager_with_nodes(2);
            let mgr_cb = Rc::clone(&manager);
            let _cancel = nodes[0].register_on_key_cancel(Rc::new(move |_| {
                mgr_cb.close();
            }));
            let _ = nodes[0].request_focus();
            let _ = manager.dispatch_key_event(&key_down());
            let _ = nodes[1].request_focus();
            let result = manager.dispatch_key_event(&key_down());
            assert_eq!(result, KeyEventResult::Ignored);
            assert!(
                manager.key_ledger.borrow_mut().forget().is_empty(),
                "closed manager must not retain a newly admitted press after superseded close"
            );
        }

        // Case B: Closing inside a modality focus listener before admission must
        // likewise leave `key_ledger` empty.
        {
            let (manager, nodes) = manager_with_nodes(1);
            manager.note_pointer_input();
            let _ = nodes[0].request_focus();
            let mgr_cb = Rc::clone(&manager);
            let node_cb = Rc::clone(&nodes[0]);
            let _sub = nodes[0].subscribe(move || {
                if node_cb.has_visible_focus() {
                    mgr_cb.close();
                }
            });
            let result = manager.dispatch_key_event(&key_down());
            assert_eq!(result, KeyEventResult::Ignored);
            assert!(
                manager.key_ledger.borrow_mut().forget().is_empty(),
                "closed manager must not retain a newly admitted press after modality close"
            );
        }
    }
}
