//! [`FocusHost`]: one focus node hosted by one element.
//!
//! The lifecycle wiring of a focus node is the same wherever the node lives:
//! it is configured from the widget, attached under the nearest enclosing
//! focus node, moved when that node changes, replaced when the widget names
//! another node, and detached when the element goes. [`Focus`] owns one
//! `FocusHost`, and so does every other element that hosts a focus node of
//! its own (ADR-0322 §1); none of them repeats the wiring.
//!
//! The host owns no element and no render object. Its owner forwards the
//! lifecycle hooks to it, tells it how the node is measured
//! ([`FocusHost::init`]) and publishes the node to the subtree
//! ([`FocusHost::provide`]).
//!
//! [`Focus`]: super::focus::Focus

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use flui_foundation::panic::FirstPanic;
use flui_foundation::{RenderId, Subscription};
use flui_interaction::focus::{
    FocusAttachment, FocusCause, FocusManager, FocusNode, FocusNodeRegistration, FocusPosition,
    FocusRequestOutcome, FocusTraversalOverrides, KeyEventHandler, KeyEventResult, NodeContext,
};
use flui_platform::input::keyboard::KeyEvent;
use flui_semantics::ActionOutcome;
use flui_view::prelude::*;
use flui_view::{ProvidedSlot, RebuildHandle};

use super::actions::FocusRecord;
use super::focus::{FocusChangeHandler, FocusParent, enclosing_focus_parent, request_autofocus};
use super::focus_reveal::{FocusRevealScope, SharedRevealTarget};
use crate::{WidgetState, WidgetStatesController};

/// A key handler as a focus widget stores it: it decides the event's
/// routing, and may write signals through the `ctx` it receives.
pub(crate) type FocusKeyHandler = Rc<dyn Fn(&mut EventContext<'_>, &KeyEvent) -> KeyEventResult>;

/// What the callbacks a [`FocusHost`] installs on its node read, and the
/// host writes: one allocation shared by the host, the node's listener and
/// its key handler.
///
/// It names the node weakly and the key handler names it weakly, so nothing
/// installed on a node keeps the node, or the host's callbacks, alive past
/// the host.
struct Shared {
    /// The focus-edge listener and the key handler open their writes from
    /// it (ADR-0086).
    writer: WriterSource,
    /// What the node's listener schedules, so the subtree that reads the
    /// node in `build` follows it. Held here rather than captured, so the
    /// listener captures this allocation alone.
    rebuild: RebuildHandle,
    /// The node the listener reads, which a live replacement moves before
    /// the focus tree announces it.
    observed_node: Cell<Weak<FocusNode>>,
    /// Last `has_focus` value for the currently observed node.
    was_focused: Cell<bool>,
    /// Whether the observed node showed the primary focus at the last
    /// notification: what the reveal and the visible-focus edge compare
    /// against.
    was_shown: Cell<bool>,
    /// Inherited-provider revision advanced by node notifications.
    node_revision: Cell<u64>,
    /// The current `on_focus_change` handler: the installed listener reads
    /// the *latest* one, so `update` writes here rather than reinstalling the
    /// listener. A handler captured by value would keep firing the one from
    /// the build that mounted it.
    on_focus_change: Cell<Option<FocusChangeHandler>>,
    /// The current `on_visible_focus_change` handler, read the same way.
    on_visible_focus_change: Cell<Option<FocusChangeHandler>>,
    /// The current `on_key_event` handler: updated in place on rebuild so
    /// re-configuring a `Focus`, `Shortcuts` or `CallbackShortcuts` neither
    /// allocates a wrapper closure nor re-registers on the node.
    on_key_event: Cell<Option<FocusKeyHandler>>,
    /// The states controller the edges write to, read the same way.
    states: Cell<Option<WidgetStatesController>>,
    /// Generation-checked ownership of the host's attachment: holding the
    /// token prevents a stale lifecycle callback from detaching a newer
    /// host. Kept here so the assistive focus request can tell whether this
    /// host still owns the node before it requests focus. `None` before
    /// `init` and after `dispose`.
    attachment: RefCell<Option<FocusAttachment>>,
    /// Where the node's shown focus is revealed (`focus_reveal.rs`).
    reveal: RevealSlot,
    /// The bindings in force at the element (ADR-0079), which a `Shortcuts`
    /// above reads from the node: this state is the node's context, so the
    /// record costs no allocation of its own.
    record: Cell<Option<FocusRecord>>,
}

impl Shared {
    /// Make this state `node`'s context, until the returned registration
    /// drops.
    fn register_on(self: &Rc<Self>, node: &Rc<FocusNode>) -> FocusNodeRegistration {
        node.register_context(Rc::clone(self) as NodeContext)
    }
}

/// The record a focus host left as `context` of its node, or `None` when
/// the context is another widget's or the host records nothing.
pub(crate) fn hosted_record(context: &NodeContext) -> Option<FocusRecord> {
    cloned(&context.downcast_ref::<Shared>()?.record)
}

/// Wrap the host's [`Shared::on_key_event`] cell into the node's shape,
/// opening its write from the host's writer source. A handler that outlives
/// its host (an external node another host adopted) ignores the event.
fn shared_key_handler(shared: &Rc<Shared>) -> KeyEventHandler {
    let shared = Rc::downgrade(shared);
    Rc::new(move |event| {
        let Some(shared) = shared.upgrade() else {
            return KeyEventResult::Ignored;
        };
        let Some(handler) = cloned(&shared.on_key_event) else {
            return KeyEventResult::Ignored;
        };
        shared.writer.write(|ctx| handler(ctx, event))
    })
}

/// Which side is authoritative for the configuration stored on a focus node.
///
/// An external node is always *hosted* by the widget — attached, reparented,
/// and detached with it — but it can follow either configuration policy. A
/// managed external node lets the widget manage explicitly supplied
/// attributes. An external source leaves every node attribute under the
/// caller's control.
#[derive(Clone, Copy)]
pub(crate) enum FocusNodeOwnership<'config> {
    Internal,
    ManagedExternal(&'config Rc<FocusNode>),
    ExternalSource(&'config Rc<FocusNode>),
}

/// What a widget asks of the focus node its element hosts.
#[derive(Clone)]
pub(crate) struct FocusConfig {
    /// The external node to host, `None` for a node of the host's own;
    /// read through [`node_ownership`](Self::node_ownership).
    external_node: Option<Rc<FocusNode>>,
    /// Whether `external_node` is the source of truth for its attributes.
    /// Held beside the node rather than in an enum with it, so the flag
    /// shares a word with the others and a control's view stays smaller.
    external_source: bool,
    pub(crate) autofocus: bool,
    pub(crate) can_request_focus: Option<bool>,
    pub(crate) skip_traversal: Option<bool>,
    pub(crate) descendants_are_focusable: Option<bool>,
    pub(crate) debug_label: Option<&'static str>,
    /// What few widgets set, shared, so a copy of the view clones a
    /// pointer, and absent otherwise: a control's view holds none of it.
    pub(crate) rare: Option<Rc<RareFocusConfig>>,
}

/// The parts of a [`FocusConfig`] a control on the interactive node never
/// sets: the handlers a [`Focus`](super::focus::Focus) is given and its
/// traversal links.
#[derive(Clone, Default)]
pub(crate) struct RareFocusConfig {
    pub(crate) on_focus_change: Option<FocusChangeHandler>,
    pub(crate) on_visible_focus_change: Option<FocusChangeHandler>,
    pub(crate) on_key_event: Option<FocusKeyHandler>,
    pub(crate) traversal_overrides: Option<FocusTraversalOverrides>,
}

/// Where a host reports its two focus edges: the handlers its widget was
/// given, and the states controller its owner writes `Focused` and
/// `FocusVisible` to before they run (ADR-0322 §3). The host writes the
/// states itself, so a control rebuilt with the controller it had wraps
/// nothing for the build.
#[derive(Clone, Default)]
pub(crate) struct FocusEdges {
    /// Called as the node or a descendant gains or loses the focus.
    pub(crate) focused: Option<FocusChangeHandler>,
    /// Called as the node gains or loses the shown primary focus.
    pub(crate) shown: Option<FocusChangeHandler>,
    /// Written on each edge, before its handler runs.
    pub(crate) states: Option<WidgetStatesController>,
}

impl FocusConfig {
    /// A widget-owned node with every attribute at its default.
    pub(crate) fn new() -> Self {
        Self {
            external_node: None,
            external_source: false,
            autofocus: false,
            can_request_focus: None,
            skip_traversal: None,
            descendants_are_focusable: None,
            debug_label: None,
            rare: None,
        }
    }

    /// A widget-owned node labelled `debug_label`.
    pub(crate) fn labelled(debug_label: &'static str) -> Self {
        Self {
            debug_label: Some(debug_label),
            ..Self::new()
        }
    }

    /// Which side is authoritative for the hosted node's configuration.
    pub(crate) fn node_ownership(&self) -> FocusNodeOwnership<'_> {
        match (&self.external_node, self.external_source) {
            (None, _) => FocusNodeOwnership::Internal,
            (Some(node), false) => FocusNodeOwnership::ManagedExternal(node),
            (Some(node), true) => FocusNodeOwnership::ExternalSource(node),
        }
    }

    /// Host `node`, managing the attributes the widget supplies.
    pub(crate) fn host_managed(&mut self, node: Rc<FocusNode>) {
        self.external_node = Some(node);
        self.external_source = false;
    }

    /// Host `node` as the source of truth for all of its attributes.
    pub(crate) fn host_source(&mut self, node: Rc<FocusNode>) {
        self.external_node = Some(node);
        self.external_source = true;
    }

    /// The rare parts to write, allocated on the first one a widget sets.
    pub(crate) fn rare_mut(&mut self) -> &mut RareFocusConfig {
        Rc::make_mut(self.rare.get_or_insert_with(Rc::default))
    }

    /// The edge handlers this configuration was given.
    pub(crate) fn edges(&self) -> FocusEdges {
        self.rare
            .as_deref()
            .map_or_else(FocusEdges::default, |rare| FocusEdges {
                focused: rare.on_focus_change.clone(),
                shown: rare.on_visible_focus_change.clone(),
                states: None,
            })
    }

    fn on_key_event(&self) -> Option<&FocusKeyHandler> {
        self.rare.as_deref()?.on_key_event.as_ref()
    }

    fn traversal_overrides(&self) -> Option<&FocusTraversalOverrides> {
        self.rare.as_deref()?.traversal_overrides.as_ref()
    }

    fn sync_traversal_overrides(
        &self,
        node: &Rc<FocusNode>,
        registrations: &mut RareHostRegistrations,
    ) {
        if matches!(self.node_ownership(), FocusNodeOwnership::ExternalSource(_)) {
            if let Some(previous) = registrations.take_traversal() {
                previous.relinquish();
            }
        } else {
            match self.traversal_overrides() {
                Some(overrides) => {
                    registrations
                        .put_traversal(node.register_traversal_overrides(overrides.clone()));
                }
                None => drop(registrations.take_traversal()),
            }
        }
    }

    /// The node the host will drive: the external one, or a fresh one.
    ///
    /// A fresh node is the host's alone: once the host lets it go, a
    /// request a stale callback still makes on it answers
    /// [`Stale`](flui_interaction::focus::FocusRequestOutcome::Stale) rather than
    /// waiting for an attachment that will never come.
    fn make_node(&self) -> Rc<FocusNode> {
        match self.node_ownership() {
            FocusNodeOwnership::Internal => {
                let node = FocusNode::with_debug_label(self.debug_label.unwrap_or("Focus"));
                flui_interaction::__runtime::mark_widget_owned(&node);
                node
            }
            FocusNodeOwnership::ManagedExternal(node)
            | FocusNodeOwnership::ExternalSource(node) => Rc::clone(node),
        }
    }

    /// Structural flag values to apply atomically once an unsettled attach or
    /// replacement passes validation.
    fn initial_flags(&self) -> flui_interaction::__runtime::FocusNodeFlags {
        match self.node_ownership() {
            FocusNodeOwnership::Internal => flui_interaction::__runtime::FocusNodeFlags {
                can_request_focus: Some(self.can_request_focus.unwrap_or(true)),
                skip_traversal: Some(self.skip_traversal.unwrap_or(false)),
                descendants_are_focusable: Some(self.descendants_are_focusable.unwrap_or(true)),
                traversal_edge_behavior: None,
            },
            FocusNodeOwnership::ManagedExternal(_) => flui_interaction::__runtime::FocusNodeFlags {
                can_request_focus: self.can_request_focus,
                skip_traversal: self.skip_traversal,
                descendants_are_focusable: self.descendants_are_focusable,
                traversal_edge_behavior: None,
            },
            FocusNodeOwnership::ExternalSource(_) => {
                flui_interaction::__runtime::FocusNodeFlags::default()
            }
        }
    }

    /// Install key-handler and traversal registrations on an already-owned node
    /// after structural attach or replacement committed.
    fn install_registrations(
        &self,
        node: &Rc<FocusNode>,
        registrations: &mut RareHostRegistrations,
        shared: &Rc<Shared>,
    ) {
        self.sync_traversal_overrides(node, registrations);
        self.sync_key_handler(node, registrations, shared);
    }

    fn sync_key_handler(
        &self,
        node: &Rc<FocusNode>,
        registrations: &mut RareHostRegistrations,
        shared: &Rc<Shared>,
    ) {
        match self.node_ownership() {
            FocusNodeOwnership::Internal => {
                if let Some(handler) = self.on_key_event() {
                    let previous = shared.on_key_event.replace(Some(Rc::clone(handler)));
                    if !registrations.key_handler_is_current() {
                        registrations.put_key_handler(
                            node.register_on_key_event(shared_key_handler(shared)),
                        );
                    }
                    drop(previous);
                } else {
                    let old_reg = registrations.take_key_handler();
                    node.clear_on_key_event();
                    let old_handler = shared.on_key_event.take();
                    drop((old_reg, old_handler));
                }
            }
            FocusNodeOwnership::ManagedExternal(_) => {
                if let Some(handler) = self.on_key_event() {
                    let previous = shared.on_key_event.replace(Some(Rc::clone(handler)));
                    if !registrations.key_handler_is_current() {
                        registrations.put_key_handler(
                            node.register_on_key_event(shared_key_handler(shared)),
                        );
                    }
                    drop(previous);
                }
            }
            FocusNodeOwnership::ExternalSource(_) => {
                if let Some(registration) = registrations.take_key_handler() {
                    registration.relinquish();
                }
                drop(shared.on_key_event.take());
            }
        }
    }

    /// Apply this configuration's node-attribute policy.
    ///
    /// Internal nodes receive a complete configuration, including defaults.
    /// A regular external node receives only explicit overrides, preserving
    /// caller state for omitted properties. A source-of-truth external node
    /// is never mutated. The generation-checked registration carries
    /// ownership across a managed-external rebuild that drops an override:
    /// the handler remains installed by design, but cleanup cannot erase a
    /// value written later by the external owner.
    fn configure(
        &self,
        node: &Rc<FocusNode>,
        registrations: &mut RareHostRegistrations,
        shared: &Rc<Shared>,
    ) {
        match self.node_ownership() {
            FocusNodeOwnership::Internal => {
                node.set_can_request_focus(self.can_request_focus.unwrap_or(true));
                node.set_skip_traversal(self.skip_traversal.unwrap_or(false));
                node.set_descendants_are_focusable(self.descendants_are_focusable.unwrap_or(true));
            }
            FocusNodeOwnership::ManagedExternal(_) => {
                if let Some(can_request_focus) = self.can_request_focus {
                    node.set_can_request_focus(can_request_focus);
                }
                if let Some(skip_traversal) = self.skip_traversal {
                    node.set_skip_traversal(skip_traversal);
                }
                if let Some(descendants_are_focusable) = self.descendants_are_focusable {
                    node.set_descendants_are_focusable(descendants_are_focusable);
                }
            }
            FocusNodeOwnership::ExternalSource(_) => {}
        }
        self.sync_key_handler(node, registrations, shared);
    }
}

/// The host's ownership of what it installs on its node for the rare parts
/// of its configuration: the key handler and the traversal links. A
/// control sets neither, so the two live behind one box, made on the first
/// registration of either and kept.
#[derive(Default)]
struct RareHostRegistrations(Option<Box<RareHostSlots>>);

#[derive(Default)]
struct RareHostSlots {
    /// Generation-checked ownership of the key handler this host installed.
    ///
    /// External source-of-truth nodes keep caller-owned handlers intact.
    /// Managed external nodes may retain an explicitly installed handler when
    /// a later configuration omits the override, so ownership is stateful
    /// rather than inferred from only the latest configuration.
    key_handler: Option<FocusNodeRegistration>,
    /// Generation-checked ownership of the traversal links.
    traversal: Option<FocusNodeRegistration>,
}

impl RareHostRegistrations {
    fn slots(&mut self) -> &mut RareHostSlots {
        self.0.get_or_insert_with(Box::default)
    }

    /// Hold `registration`; the one it replaces drops after it is held.
    fn put_key_handler(&mut self, registration: FocusNodeRegistration) {
        drop(self.slots().key_handler.replace(registration));
    }

    fn take_key_handler(&mut self) -> Option<FocusNodeRegistration> {
        self.0.as_mut()?.key_handler.take()
    }

    fn key_handler_is_current(&self) -> bool {
        self.0
            .as_ref()
            .and_then(|slots| slots.key_handler.as_ref())
            .is_some_and(FocusNodeRegistration::is_current)
    }

    /// Hold `registration`; the one it replaces drops after it is held.
    fn put_traversal(&mut self, registration: FocusNodeRegistration) {
        drop(self.slots().traversal.replace(registration));
    }

    fn take_traversal(&mut self) -> Option<FocusNodeRegistration> {
        self.0.as_mut()?.traversal.take()
    }
}

/// A copy of what `cell` holds, left in place. The host's cells hold `Rc`s
/// and `Weak`s, whose clone runs no user code, so no borrow can be open
/// while a callback read from one runs.
fn cloned<T: Clone + Default>(cell: &Cell<T>) -> T {
    let value = cell.take();
    let copy = value.clone();
    cell.set(value);
    copy
}

/// Report one focus edge: write `state` to `states`, then call `handler`,
/// in one write (ADR-0086). The controller's value is committed before its
/// listeners and the handler run (ADR-0287); a listener that panics
/// leaves the handler uncalled, as one handler wrapping the other would.
fn report_edge(
    writer: &WriterSource,
    states: Option<&WidgetStatesController>,
    state: WidgetState,
    handler: Option<&FocusChangeHandler>,
    on: bool,
) {
    if states.is_none() && handler.is_none() {
        return;
    }
    writer.write(|ctx| {
        if let Some(states) = states {
            states.update(state, on);
        }
        if let Some(handler) = handler {
            handler(ctx, on);
        }
    });
}

/// Looks up the focused widget's live render node, when anchored.
pub(crate) type RenderIdProvider = Rc<dyn Fn() -> Option<RenderId>>;

/// What a shown focus on a hosted node is revealed through: the nearest
/// reveal scope above the element, the node's live geometry and its render
/// node, all acquired in lifecycle hooks.
#[derive(Default)]
struct RevealSlot {
    target: Cell<Option<SharedRevealTarget>>,
    rect: Cell<Option<Rc<dyn FocusPosition>>>,
    render_id: Cell<Option<RenderIdProvider>>,
}

impl RevealSlot {
    /// The node took the shown primary focus: hand its measured rectangle to
    /// the scope above. Nothing to reveal before the node's first layout.
    /// Neither cell stays borrowed while the scope runs.
    fn reveal(&self) {
        let target = cloned(&self.target);
        let provider = cloned(&self.rect);
        let render_id = cloned(&self.render_id).and_then(|get| get());
        let (Some(target), Some(provider)) = (target, provider) else {
            return;
        };
        if let Some(rect) = provider.rect() {
            target.reveal(rect, 0.0, render_id);
        }
    }
}

/// One focus node and its place in the presentation's focus tree, for the
/// lifetime of the element that owns this host.
pub(crate) struct FocusHost {
    /// What the host installed for its key handler and traversal links.
    rare: RareHostRegistrations,
    /// What the callbacks installed on the node read.
    shared: Rc<Shared>,
    node: Rc<FocusNode>,
    /// Whether `node` is the one this host made for itself. A refused
    /// replacement leaves the hosted node behind the configuration, so an
    /// update compares the configuration with this, not with the previous
    /// one.
    owns_node: bool,
    /// The exact presentation-local manager acquired from the mounting build
    /// owner. Listener removal must go back to this same instance.
    focus_manager: Rc<FocusManager>,
    /// The node this one currently hangs under; `dependencies_changed`
    /// moves it when the provider changes.
    parent: Option<Rc<FocusNode>>,
    /// Generation-checked ownership of the geometry source installed on the
    /// current node.
    position_registration: Option<FocusNodeRegistration>,
    /// Generation-checked ownership of the node's context: the shared
    /// state, whose record is the bindings in force at the element.
    context_registration: Option<FocusNodeRegistration>,
    /// Listener installed on the current node. It drives both inherited
    /// dependents and the optional focus-edge callbacks.
    focus_subscription: Option<Subscription>,
    /// Captured at `new` and consumed in `init` once structural attachment
    /// commits, so a refused external mount never mutates a node owned by
    /// another widget.
    pending_config: Option<FocusConfig>,
    /// Captured at `new`: `init` has no configuration.
    autofocus: bool,
    /// One-shot latch: whether this host has already attempted its
    /// autofocus request.
    /// Set the moment the attempt is made, win or lose (an already-focused
    /// sibling can still make the attempt lose), so a later update that
    /// merely re-asserts the same `autofocus` value does not re-request.
    did_autofocus: bool,
}

impl FocusHost {
    /// Makes or takes the node without mutating an external node yet, reporting
    /// the node's focus edges to `edges` and holding the owner's focus manager
    /// and rebuild handle from `ctx`. Nothing is acquired or written to an
    /// external node until [`init`](Self::init) commits structural ownership.
    pub(crate) fn new(config: &FocusConfig, edges: FocusEdges, ctx: &dyn LifecycleContext) -> Self {
        let node = config.make_node();
        let shared = Rc::new(Shared {
            writer: ctx.writer_source(),
            rebuild: ctx.rebuild_handle(),
            observed_node: Cell::new(Rc::downgrade(&node)),
            was_focused: Cell::new(false),
            was_shown: Cell::new(false),
            node_revision: Cell::new(0),
            on_focus_change: Cell::new(edges.focused),
            on_visible_focus_change: Cell::new(edges.shown),
            on_key_event: Cell::new(None),
            states: Cell::new(edges.states),
            attachment: RefCell::new(None),
            reveal: RevealSlot::default(),
            record: Cell::new(None),
        });
        Self {
            shared,
            node,
            owns_node: matches!(config.node_ownership(), FocusNodeOwnership::Internal),
            rare: RareHostRegistrations::default(),
            focus_manager: ctx.focus_manager(),
            parent: None,
            position_registration: None,
            context_registration: None,
            focus_subscription: None,
            pending_config: Some(config.clone()),
            autofocus: config.autofocus,
            did_autofocus: false,
        }
    }

    /// The hosted node.
    pub(crate) fn node(&self) -> &Rc<FocusNode> {
        &self.node
    }

    /// The rebuild-on-focus-change listener: descendants that read the node's
    /// state during build stay current, and the edge callbacks fire.
    fn add_focus_listener(&self, node: &Rc<FocusNode>) -> Subscription {
        let shared = Rc::clone(&self.shared);
        node.subscribe(move || {
            let next_revision = shared
                .node_revision
                .get()
                .checked_add(1)
                .expect("BUG: Focus inherited revision exhausted");
            shared.node_revision.set(next_revision);
            shared
                .rebuild
                .schedule(flui_view::RebuildReason::StateChange);

            // The host holds the node it observes; a notification that
            // arrives after the host let it go has nothing to report.
            let Some(node) = cloned(&shared.observed_node).upgrade() else {
                return;
            };
            let now_focused = node.has_focus();
            let now_shown = node.has_visible_focus();
            drop(node);
            // The two edges and the reveal each finish whatever the one
            // before it did: a handler is user code, and one that panics
            // must not leave the shown focus unreported (ADR-0281).
            let mut failure = FirstPanic::new();
            if shared.was_focused.replace(now_focused) != now_focused {
                // FocusNode clones its listener list before dispatch, so
                // user code may synchronously move focus. The callback is
                // cloned out of its cell before it runs for the same
                // re-entrancy reason: an `update` it causes replaces the cell.
                let handler = cloned(&shared.on_focus_change);
                let states = cloned(&shared.states);
                failure.contain(|| {
                    report_edge(
                        &shared.writer,
                        states.as_ref(),
                        WidgetState::Focused,
                        handler.as_ref(),
                        now_focused,
                    );
                });
            }
            // Recorded before user code runs, so a notification it causes
            // compares against this one's value.
            let was_shown = shared.was_shown.replace(now_shown);
            if was_shown != now_shown {
                let handler = cloned(&shared.on_visible_focus_change);
                let states = cloned(&shared.states);
                failure.contain(|| {
                    report_edge(
                        &shared.writer,
                        states.as_ref(),
                        WidgetState::FocusVisible,
                        handler.as_ref(),
                        now_shown,
                    );
                });
            }
            // Shown focus is never left where the user cannot see it
            // (WCAG 2.4.11): on the edge into it, the scopes above bring the
            // node into view.
            if now_shown && !was_shown {
                failure.contain(|| shared.reveal.reveal());
            }
            failure.resume();
        })
    }

    /// Record the bindings in force at the element on the node (ADR-0079):
    /// the owner's `Actions` chain and platform convention. The owner calls
    /// it when its own bindings change between dependency changes.
    pub(crate) fn record(&mut self, record: Option<FocusRecord>) {
        let held = cloned(&self.shared.record);
        let unchanged = match (&record, &held) {
            (Some(new), Some(held)) => new.same_as(held),
            (None, None) => true,
            _ => false,
        };
        if unchanged
            && self
                .context_registration
                .as_ref()
                .is_none_or(FocusNodeRegistration::is_current)
        {
            return;
        }
        let recorded = record.is_some();
        // The replaced record drops once the cell holds its successor.
        drop(self.shared.record.replace(record));
        // Register before the old token drops: the old one is no longer
        // current then, so dropping it leaves the new one in place.
        self.context_registration = recorded.then(|| self.shared.register_on(&self.node));
    }

    fn install_focus_listener(&mut self) {
        if self.focus_subscription.is_some() {
            return;
        }
        self.shared.was_focused.set(self.node.has_focus());
        self.shared.was_shown.set(self.node.has_visible_focus());
        self.focus_subscription = Some(self.add_focus_listener(&self.node));
    }

    /// A one-shot autofocus attempt, made the first time `autofocus` is (or
    /// becomes) `true` and never repeated: `did_autofocus` latches whether or
    /// not the attempt won the focus. Only when the enclosing scope has
    /// nothing focused yet does the request land. Synchronous — FLUI has no
    /// end-of-frame focus batch.
    ///
    /// Derives the nearest scope from `parent` (kept current by `init` and
    /// `dependencies_changed`) rather than an ambient `BuildContext` lookup,
    /// so it can run from [`update`](Self::update) too, which has no context.
    fn try_autofocus(&mut self) {
        if self.did_autofocus || !self.autofocus {
            return;
        }
        self.did_autofocus = true;
        request_autofocus(self.parent.as_ref(), &self.focus_manager, &self.node);
    }

    /// Listen, attach, autofocus — in that order, so a focus request queued
    /// on an external node before mount is observed when attach fulfills it.
    ///
    /// `position` says where the node is: arrow keys, Tab and the reveal on
    /// focus read it. The owner builds it from whatever it lays out — an
    /// anchor over its child, or its own render object.
    /// `record` is what [`record`](Self::record) takes: the bindings in force
    /// at the element when it mounts.
    pub(crate) fn init(
        &mut self,
        ctx: &dyn LifecycleContext,
        position: Rc<dyn FocusPosition>,
        render_id_provider: RenderIdProvider,
        record: Option<FocusRecord>,
    ) {
        let parent = enclosing_focus_parent(ctx);
        let initial_config = self.pending_config.take();
        let flags = initial_config
            .as_ref()
            .map_or_else(Default::default, FocusConfig::initial_flags);
        let (attachment, settlement) =
            flui_interaction::__runtime::attach_focus_node_unsettled(&parent, &self.node, flags)
                .unwrap_or_else(|error| {
                    crate::interaction::focus::refused_focus_node("Focus", &error)
                });
        drop(self.shared.attachment.replace(Some(attachment)));
        self.parent = Some(parent);
        // Install our own focus subscription before any registration write that
        // may drop a prior caller value on an external node (and before
        // settlement), so no focus gain is swallowed. `BuildOwner::create_and_init`
        // drops a half-built state without calling `dispose` when `init_state`
        // panics, so guard every post-attach step under `FirstPanic` and run
        // `dispose` while not unwinding before propagating the first panic
        // (ADR-0281).
        self.install_focus_listener();
        // Kept here for the reveal, and for a replacement node to receive
        // the same one without reacquiring lifecycle-only context.
        self.shared.reveal.rect.set(Some(Rc::clone(&position)));
        self.shared.reveal.render_id.set(Some(render_id_provider));
        self.shared.reveal.target.set(FocusRevealScope::of(ctx));

        let mut failure = FirstPanic::new();
        if let Some(config) = initial_config.as_ref() {
            failure.contain(|| {
                config.install_registrations(&self.node, &mut self.rare, &self.shared);
            });
        }
        if !failure.is_held() {
            failure.contain(|| {
                let registration = self.node.register_position(position);
                self.position_registration = Some(registration);
            });
        }
        if !failure.is_held() {
            failure.contain(|| self.record(record));
        }
        if !failure.is_held() {
            failure.contain(|| settlement.settle());
        }
        if !failure.is_held() {
            failure.contain(|| self.try_autofocus());
        }
        if failure.is_held() {
            failure.contain(|| self.dispose());
            failure.resume();
        }
    }

    /// The owner's `did_change_dependencies`: when the enclosing focus node
    /// changed, move the hosted node — with focus — under the new parent, via
    /// ADR-0026's adopt.
    pub(crate) fn dependencies_changed(
        &mut self,
        ctx: &dyn LifecycleContext,
        record: Option<FocusRecord>,
    ) {
        let parent = enclosing_focus_parent(ctx);
        if self
            .parent
            .as_ref()
            .is_none_or(|held| !Rc::ptr_eq(held, &parent))
        {
            self.shared
                .attachment
                .borrow()
                .as_ref()
                .expect("BUG: a mounted focus host must retain its FocusAttachment")
                .reparent(&parent)
                .expect("BUG: a focus host could not reparent within its presentation focus tree");
            self.parent = Some(parent);
        }
        self.record(record);
        self.shared.reveal.target.set(FocusRevealScope::of(ctx));
    }

    /// The owner's `did_update_view`: follow a new configuration, reporting
    /// to `edges`.
    pub(crate) fn update(&mut self, config: &FocusConfig, edges: FocusEdges) {
        // Install the current callbacks before any node replacement can emit
        // a focus edge. The node subscription always reads these cells.
        // The replaced handlers drop once the cells hold the new ones: a
        // capture's destructor is user code.
        let replaced = (
            self.shared.on_focus_change.replace(edges.focused),
            self.shared.on_visible_focus_change.replace(edges.shown),
            self.shared.states.replace(edges.states),
        );
        drop(replaced);

        // Against the hosted node, not the previous configuration: a
        // replacement refused earlier left the node behind the one it was
        // asked for.
        let node_changed = match config.node_ownership() {
            FocusNodeOwnership::Internal => !self.owns_node,
            FocusNodeOwnership::ManagedExternal(node)
            | FocusNodeOwnership::ExternalSource(node) => !Rc::ptr_eq(node, &self.node),
        };

        if node_changed {
            let replacement = config.make_node();
            // Validate and commit the structural replacement before mutating
            // any property on `replacement`: a refused replacement leaves an
            // external node owned by another widget untouched.
            let replaced = {
                let attachment = self.shared.attachment.borrow();
                let attachment = attachment
                    .as_ref()
                    .expect("BUG: a mounted focus host must retain its FocusAttachment");
                flui_interaction::__runtime::replace_focus_node_unsettled(
                    attachment,
                    &replacement,
                    config.initial_flags(),
                )
            };
            let (replacement_attachment, settlement) = match replaced {
                Ok(committed) => committed,
                Err(error) => {
                    // Refused before anything changed: a focus listener is
                    // running, or another widget hosts the replacement. Keep
                    // hosting the current node; the next update compares
                    // against it and tries the replacement again.
                    self.autofocus = config.autofocus;
                    tracing::warn!(%error, "Focus kept its node: the replacement was refused");
                    self.try_autofocus();
                    return;
                }
            };

            // Commit all zero-user-code ownership state before settling user
            // focus listeners, and defer registration writes and old
            // registration drops until after `settlement.settle()`: a user
            // `Drop` running between `replace_focus_node_unsettled` and
            // `settle` could otherwise panic before settlement or re-enter
            // `FocusManager` while primary focus is transiently cleared.
            let old_rare = std::mem::take(&mut self.rare);
            let old_key_handler = self.shared.on_key_event.take();
            let old_position = self.position_registration.take();
            let old_context = self.context_registration.take();
            let replacement_focus_subscription = self.add_focus_listener(&replacement);
            let previous_subscription = self
                .focus_subscription
                .replace(replacement_focus_subscription);
            // Retain the displaced node across `settlement.settle()` so dropping
            // the last strong handle to a widget-owned node (and any user state
            // attached to it) never runs before ownership commit or settlement.
            let old_node = std::mem::replace(&mut self.node, replacement);
            self.owns_node = matches!(config.node_ownership(), FocusNodeOwnership::Internal);
            self.shared.observed_node.set(Rc::downgrade(&self.node));
            drop(self.shared.attachment.replace(Some(replacement_attachment)));
            self.autofocus = config.autofocus;

            let mut failure = FirstPanic::new();
            failure.contain(|| settlement.settle());
            drop(previous_subscription);
            failure.contain(|| drop(old_rare));
            failure.contain(|| drop(old_key_handler));
            failure.contain(|| drop(old_position));
            failure.contain(|| drop(old_context));
            failure.contain(|| drop(old_node));
            failure.contain(|| {
                config.install_registrations(&self.node, &mut self.rare, &self.shared);
            });
            if let Some(provider) = cloned(&self.shared.reveal.rect) {
                failure.contain(|| {
                    self.position_registration = Some(self.node.register_position(provider));
                });
            }
            if cloned(&self.shared.record).is_some() {
                failure.contain(|| {
                    self.context_registration = Some(self.shared.register_on(&self.node));
                });
            }
            if !failure.is_held() {
                failure.contain(|| self.try_autofocus());
            }
            failure.resume();
            return;
        }
        // Re-sync flags and handlers from the latest configuration.
        config.sync_traversal_overrides(&self.node, &mut self.rare);
        config.configure(&self.node, &mut self.rare, &self.shared);

        self.autofocus = config.autofocus;
        // The changed-`autofocus` guard is `try_autofocus`'s own latch: an
        // update that flips `autofocus` from `false` to `true` makes the one
        // still-unattempted request; one that repeats an already-`true`
        // value does nothing.
        self.try_autofocus();
    }

    /// The owner's `dispose`: detach the node and release what this host
    /// installed on it.
    pub(crate) fn dispose(&mut self) {
        // An external node outlives its host: it must not keep measuring a
        // dead element, calling a host-owned key handler or holding the
        // host's state as its context, whoever owns the attachment now. Each
        // registration is generation-checked: dropping it clears the node's
        // property only while the node still holds this host's write of it,
        // so a newer host or the caller keeps whatever it installed since.
        drop(std::mem::take(&mut self.rare));
        drop(self.position_registration.take());
        drop(self.context_registration.take());
        drop(self.focus_subscription.take());
        drop(self.shared.reveal.target.take());
        drop(self.shared.reveal.rect.take());
        // The generation-checked attachment is the sole detach authority:
        // an old host cannot detach a node that a newer host adopted.
        if let Some(attachment) = self.shared.attachment.take() {
            let _ = attachment.detach();
        }
        // Whatever still names the shared state (a node listener or key
        // handler a caller kept) keeps none of the host's callbacks or
        // bindings. They drop last: a handler's captures are user code.
        let record = self.shared.record.take();
        let focused = self.shared.on_focus_change.take();
        let shown = self.shared.on_visible_focus_change.take();
        let key = self.shared.on_key_event.take();
        let states = self.shared.states.take();
        drop((record, focused, shown, key, states));
        self.parent = None;
    }

    /// Publishes the hosted node as the parent of the focus nodes under the
    /// owner. The revision follows the node's notifications, so a dependent
    /// that reads the node's state in `build` rebuilds with it.
    pub(crate) fn provide(&self, values: &mut ProvidedSlot<'_>) {
        values.value(FocusParent {
            parent: Rc::clone(&self.node),
            revision: self.shared.node_revision.get(),
        });
    }

    /// The focus request assistive technology makes on the node, or `None`
    /// when another host has adopted the node: only the current attachment
    /// may focus it, so this element neither advertises nor performs a
    /// request on the adopter's behalf. The request checks the attachment
    /// again when it runs.
    ///
    /// Assistive technology moving focus is keyboard-like focus: the
    /// indicator shows, as it does after Tab.
    pub(crate) fn assistive_focus_request(&self) -> Option<impl Fn() -> ActionOutcome + 'static> {
        if !self
            .shared
            .attachment
            .borrow()
            .as_ref()
            .is_some_and(FocusAttachment::is_attached)
        {
            return None;
        }
        let node = Rc::clone(&self.node);
        let shared = Rc::downgrade(&self.shared);
        Some(move || {
            let attached = shared.upgrade().is_some_and(|shared| {
                shared
                    .attachment
                    .borrow()
                    .as_ref()
                    .is_some_and(FocusAttachment::is_attached)
            });
            if attached {
                focus_as_asked(&node)
            } else {
                ActionOutcome::NotPerformed
            }
        })
    }
}

/// Moves the focus to `node` as an assistive technology asked, and answers whether it was let.
pub(crate) fn focus_as_asked(node: &Rc<FocusNode>) -> ActionOutcome {
    match node.request_focus_with(FocusCause::Assistive) {
        FocusRequestOutcome::Focused | FocusRequestOutcome::Queued => ActionOutcome::Performed,
        _ => ActionOutcome::NotPerformed,
    }
}
