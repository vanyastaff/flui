//! [`RouteBinding`] — the owned capability a route uses to drive its own
//! lifecycle: the route-animation seam.
//!
//! `RouteBinding` itself stays private — it can finalize and dispose routes — but
//! the opaque [`RouteBindingSlot`] a route hands the
//! navigator to receive one is exported. See *Correction 2* and its resolution below.
//!
//! # Why routes do not call the navigator directly
//!
//! A route finishing during a flush (e.g. from `did_pop`) needs the navigator to
//! finalize it. Mutating the entry **immediately** while declining to start a
//! *nested* flush is the shape that is needed; a push-completion, by contrast,
//! must never land inside a flush.
//!
//! # Correction 1 to ADR-0020: a direct callback would re-enter the flush
//!
//! ADR-0020 proposed a `RouteBinding` exposing `notify_push_completed()` and
//! `finalize()` as direct navigator callbacks. That cannot work.
//! `NavigatorShared::mutate` holds `history.borrow_mut()` for the whole flush, so
//! a route calling back into `RouteHistory` from `did_pop` would find the
//! history already borrowed.
//!
//! So a binding **enqueues a [`RouteCommand`]** onto a queue in its own cell,
//! then calls a `wake` closure. `wake` tries to borrow the history: if it gets
//! the borrow we are outside a flush and the commands are applied and flushed
//! at once; if the history is busy, a flush is in progress on this thread and
//! *that* flush drains the queue before it returns. The queue is the "is a
//! flush running" check, expressed as ownership rather than as a flag.
//!
//! This preserves both invariants: `RouteHistory` never learns about the
//! navigator (so the route stack stays pure data), and the
//! `BUG: flush_history_updates re-entered` assert stays reachable for a genuinely
//! recursive `flush()` — which is what it was always guarding.
//!
//! **Superseded, `notify_push_completed()` half only (ADR-0064).** A route no
//! longer raises its own `PushCompleted` command: `AnimationController`'s
//! run-starting methods now return the `AnimationRunFuture` the entrance transition
//! ends on, `Route::did_push` hands it out as
//! [`PushCompletion::Animating`](super::route::PushCompletion::Animating),
//! and `NavigatorShared::apply` registers a continuation on it directly —
//! pushing straight onto the same [`RouteCommandQueue`], with no `RouteBinding`
//! and no `wake` closure in between. `finalize()` below is unaffected and
//! still takes the queue-plus-`wake` shape this section describes.
//!
//! # Correction 2 to ADR-0020: `install(&mut self, binding)` cannot be
//!
//! `Route` is public. Threading a `&RouteBinding` through
//! `Route::install` would force `RouteBinding` into the public surface, which
//! was explicitly not authorized. The binding was therefore delivered
//! through `BoundRoute`, a private trait, from a private `push_bound` — which is
//! why `RouteId` is minted up front rather than inside `RouteRecord::erase`.
//!
//! **Resolution.** `PageRoute` and `PopupRoute` are public and must be
//! pushable through the one public `NavigatorHandle::push`, so a private
//! `push_bound` no longer works. `BoundRoute` is gone. In its place
//! [`NavigatorRoute::binding_slot`] returns an optional [`RouteBindingSlot`]: a
//! public, opaque cell with no public accessor. `push` fills it before `install()`.
//! The capability stays private; only the *cell* is public, and a route that does
//! not animate returns `None` and never sees one.
//!
//! [`NavigatorRoute::binding_slot`]: super::overlay_route::NavigatorRoute::binding_slot

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::PressId;
use flui_view::WriterSource;

use flui_animation::{
    Animation, AnimationController, AnimationError, AnimationRegistry, AnimationRunFuture, Curve,
};

use super::modal_route::ModalHandle;
use super::page_transitions::{AdoptedTransition, AdoptedTransitions};
use super::route::RouteId;
use super::subtree::RouteSubtreeCell;
use crate::OverlayEntry;

/// A lifecycle transition a route asks its navigator to make.
///
/// Applied by [`RouteHistory`](super::history::RouteHistory) either at the head
/// of the next flush, or — when raised *during* a flush — immediately after that
/// flush's walk, which then re-runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteCommand {
    /// The entrance transition's `AnimationRunFuture` resolved, complete or
    /// canceled alike: `pushing` → `idle`, then re-flush. Raised
    /// by `NavigatorShared::await_push`'s continuation (ADR-0064), not by a
    /// route through this binding.
    PushCompleted(RouteId),
    /// The route is finished and may be disposed: the entry is finalized, then
    /// a flush runs unless one is already running.
    Finalize(RouteId),
}

/// What the mounted navigator asks of the owner of a route's transition.
pub(crate) trait TransitionOwner {
    /// Moves the transition to the clock the navigator acquired.
    fn rebind_clock(&self, animation_registry: Option<&AnimationRegistry>);

    /// Ends the entrance or the exit under way at its end: the navigator went out of sight.
    fn finish_run(&self);
}

/// What one transition route publishes about itself so the route **below** it can
/// drive its `secondary_animation`.
///
/// FLUI's routes are named by [`RouteId`] and live behind
/// `Box<dyn ErasedRoute>` inside a `RefCell`, so a route cannot reach another
/// directly. The registry is the lookup handle.
///
/// `pub` only so `crate::__test_access` can re-export it (ADR-0083 §4); the
/// module is private, so nothing else names it.
pub struct TransitionPeer {
    /// The route's **primary** animation, controller-backed.
    pub(super) animation: Option<std::rc::Rc<dyn Animation<f64>>>,
    /// Whether the route *above* can transition from this one.
    pub can_transition_from: bool,
    /// Which family of routes this one coordinates transitions with.
    pub group: TransitionGroup,
    /// Fires when the route is disposed, so the route below can release its
    /// reference to a gone route's animation.
    pub(crate) completed: super::lifecycle::Terminal<Rc<CompletedSignal>>,
    /// The owner of the transition, gone once its route is.
    pub(crate) owner: Weak<dyn TransitionOwner>,
}

impl TransitionPeer {
    /// Returns the route's primary transition animation.
    pub fn animation(&self) -> &std::rc::Rc<dyn Animation<f64>> {
        self.animation
            .as_ref()
            .expect("BUG: transition peer accessed after retirement")
    }
}

impl Clone for TransitionPeer {
    fn clone(&self) -> Self {
        Self {
            animation: self.animation.clone(),
            can_transition_from: self.can_transition_from,
            group: self.group,
            completed: super::lifecycle::Terminal::new(Rc::clone(&self.completed)),
            owner: Weak::clone(&self.owner),
        }
    }
}

impl Drop for TransitionPeer {
    fn drop(&mut self) {
        let animation = super::lifecycle::Terminal::new(self.animation.take());
        let completed = self.completed.withdraw();
        drop((animation, completed));
    }
}

impl std::fmt::Debug for TransitionPeer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransitionPeer")
            .field("can_transition_from", &self.can_transition_from)
            .field("group", &self.group)
            .finish_non_exhaustive()
    }
}

/// The family a route coordinates its transitions with.
///
/// A page route coordinates only with other page routes, while every other
/// transition route coordinates with anything that also leaves the relation
/// open — a symmetric "same family?" relation, which is what this enum
/// encodes. FLUI's routes cannot ask "is the route above a page route" — they
/// name each other by [`RouteId`] and never hold each other's object — so the
/// family travels with the published [`TransitionPeer`].
///
/// A `PopupRoute` pushed over a `PageRoute` therefore drives no secondary
/// animation on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum TransitionGroup {
    /// `TransitionRoute`'s defaults: coordinates with anything else that also
    /// leaves both predicates at `true`. `PopupRoute` lives here.
    #[default]
    Default,
    /// `PageRoute`, which coordinates only with other `PageRoute`s.
    Page,
}

/// A one-shot "this route is disposed" owner-local signal with callbacks.
///
/// FLUI's routes are driven synchronously from the flush, so a plain callback
/// list is both sufficient and observable (no future needed). Private: this is
/// the `completed` channel, added **only if** the disposal /
/// train-hopping contract needs it. It does — see `transition_route.rs`.
#[derive(Default)]
pub(crate) struct CompletedSignal {
    done: Cell<bool>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
}

impl Drop for CompletedSignal {
    fn drop(&mut self) {
        self.done.set(true);
        super::lifecycle::retire_values(std::mem::take(self.listeners.get_mut()));
    }
}

impl CompletedSignal {
    /// Run `callback` when the route completes, or **now** if it already has.
    pub(crate) fn on_completed(&self, callback: Rc<dyn Fn()>) {
        if self.done.get() {
            callback();
            return;
        }
        self.listeners.borrow_mut().push(callback);
    }

    /// Fire once. Later `on_completed` calls run immediately.
    pub(crate) fn complete(&self) {
        if self.done.replace(true) {
            return;
        }
        // Snapshot then fire: a callback may re-enter the route.
        let mut callbacks =
            super::lifecycle::Terminal::new(std::mem::take(&mut *self.listeners.borrow_mut()));
        for callback in &*callbacks {
            callback();
        }
        super::lifecycle::retire_values(callbacks.take_value());
    }
}

impl fmt::Debug for CompletedSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompletedSignal")
            .field("done", &self.done.get())
            .finish_non_exhaustive()
    }
}

/// `RouteId -> TransitionPeer`, shared by every binding a navigator mints.
pub(crate) type TransitionRegistry = Rc<super::lifecycle::TerminalMap<RouteId, TransitionPeer>>;

/// The clock a route's `AnimationController` registers with.
///
/// **Correction to ADR-0020.** `flui_animation::AnimationRegistry` is not a
/// ticker provider but a *registry* its presentation's `AnimationRegistryDriver` ticks. So the
/// seam is not "the navigator is the ticker" but "the navigator owns the `AnimationRegistry` its
/// routes register with" — which preserves the property that matters: one clock per navigator,
/// and transitions freeze when the navigator's binding stops ticking.
///
/// `None` when no `AnimationRegistryScope` is above the navigator. There is no wall-clock
/// fallback: a route owns a `DrivenController` built on this optional registry.
/// Missing clocks settle finite runs and park infinite repeats (ADR-0175).
pub(crate) type RouteAnimationRegistry = Rc<RefCell<Option<AnimationRegistry>>>;

/// `RouteId -> OverlayEntry`, the navigator's map. A route reaches **its own**
/// entry through it; the entries live on the navigator, not the route
/// (`overlay_route.rs`).
pub(crate) type RouteEntries = Rc<super::lifecycle::TerminalMap<RouteId, OverlayEntry>>;

/// `RouteId -> RouteSubtreeCell`, the navigator's way to reach a route's page
/// subtree. FLUI's routes live behind `Box<dyn ErasedRoute>` inside the
/// history's cell, so the route publishes its cell into a registry the navigator
/// owns.
pub(crate) type RouteSubtrees = Rc<super::lifecycle::TerminalMap<RouteId, RouteSubtreeCell>>;

/// `RouteId -> ModalHandle`, how the navigator (and the hero controller) set a
/// route's `offstage`. FLUI's routes are unreachable, so a `ModalRoute`
/// publishes its handle here at `install()`.
pub(crate) type RouteModals = Rc<super::lifecycle::TerminalMap<RouteId, ModalHandle>>;

/// How a route's exit transition should run, overriding its own default
/// reverse pacing for exactly one pop.
///
/// A back-gesture release animates back with a duration/curve computed from
/// the drag (the fling velocity, or the flat 350ms/
/// `curves::FAST_EASE_IN_TO_SLOW_EASE_OUT` "stay" pacing) — never the route's plain
/// reverse. FLUI has no `Route` object a gesture controller can reach to
/// override, so the navigator publishes the override here, keyed by the one
/// route it applies to, and [`RouteBinding::take_pop_pacing`] consumes it
/// exactly once, from that route's own `did_pop`.
/// A gesture-supplied easing curve is a value-only transform
/// (no tree/element access) carried from `back_gesture.rs`'s controller
/// through the pop command to `AnimationController::animate_back_curved` —
/// the same erased-`Animatable`-transform shape ADR-0021 §8 already
/// sanctions for `Hero::create_rect_tween`.
#[derive(Clone)]
pub(crate) enum PopPacing {
    /// Over a fixed duration along a curve.
    Curved {
        duration: Duration,
        curve: Rc<dyn Curve>, // see the type doc — erased easing-curve transform, ADR-0021 §8 shape
    },
    /// A fling settle starting at `velocity` controller units per second.
    Fling { velocity: f64 },
}

impl PopPacing {
    /// Starts the paced exit run on `controller`, toward 0.
    pub(crate) fn animate_back(
        self,
        controller: &AnimationController,
    ) -> Result<AnimationRunFuture, AnimationError> {
        match self {
            Self::Curved { duration, curve } => {
                controller.animate_back_curved(0.0, Some(duration), curve)
            }
            Self::Fling { velocity } => controller.fling(velocity),
        }
    }
}

/// `RouteId -> PopPacing`, a one-shot override the navigator sets immediately
/// before popping a specific route and every path removes on the way out —
/// consumed by a successful pop, and swept by the setter itself if the pop
/// never reaches that route's `did_pop` (a veto, or the route was no longer
/// current). Never a field on the route: a stored field would go stale on a
/// veto or apply to the wrong pop if a *different* route reached `did_pop`
/// first (see `navigator.rs`'s `pop_paced`).
pub(crate) type PopPacingRegistry = Rc<super::lifecycle::TerminalMap<RouteId, PopPacing>>;

/// The queue a [`RouteBinding`] writes to and a `RouteHistory` drains.
///
/// Its own cell, deliberately: it must be writable while the history's cell is
/// held by an in-progress flush.
pub(crate) type RouteCommandQueue = Rc<RefCell<VecDeque<RouteCommand>>>;

/// The `RouteId`-keyed maps a navigator owns and every binding shares.
///
/// A bundle rather than five parameters: they are created together in
/// `NavigatorHandle::new`, cloned together into every binding, and each is a
/// `RouteId -> _` map standing in for state a route object would otherwise
/// own directly.
pub(crate) struct RouteRegistries {
    closed: Cell<bool>,
    /// `RouteId -> TransitionPeer`. A **different** cell from the history's, so a
    /// route may consult it from inside a flush.
    pub(crate) peers: super::lifecycle::Terminal<TransitionRegistry>,
    /// `RouteId -> OverlayEntry`.
    pub(crate) entries: super::lifecycle::Terminal<RouteEntries>,
    /// `RouteId -> RouteSubtreeCell`.
    pub(crate) subtrees: super::lifecycle::Terminal<RouteSubtrees>,
    /// `RouteId -> ModalHandle`.
    pub(crate) modals: super::lifecycle::Terminal<RouteModals>,
    /// `RouteId -> PopPacing`, a one-shot override for the next `did_pop`.
    pub(crate) pop_pacing: super::lifecycle::Terminal<PopPacingRegistry>,
    /// The page-transition hooks in scope where the navigator is mounted
    /// (ADR-0221). Not keyed by route: a route reads it once, at install, to
    /// adopt the builder of its kind. Written by `NavigatorState` from
    /// `init_state` and `did_change_dependencies`.
    ///
    /// `None` until the navigator resolves them: before it mounts, and while
    /// it re-resolves after an ambient change. A route installed meanwhile
    /// waits in `awaiting_hooks` and adopts what arrives (ADR-0221 D2).
    transition_hooks: RefCell<Option<AdoptedTransitions>>,
    /// Routes installed while `transition_hooks` was `None`.
    awaiting_hooks: super::lifecycle::TerminalVec<AwaitingAdoption>,
    /// Moves when what the pages were built from changed outside the routes:
    /// a new `Router` or `WidgetsApp` view (Flutter's `changedExternalState`,
    /// which `Navigator.didUpdateWidget` sends every route). A route builds its
    /// page again only when this moved since it last did, so a push, a pop or
    /// an offstage change rebuilds its transitions and keeps its page.
    page_generation: Cell<u64>,
    /// Says which press the callback that pushes a route answers. `None` before the navigator is
    /// mounted.
    pub(super) writer: RefCell<Option<WriterSource>>,
}

/// What a route finds when it looks for its page-transition hook at install.
pub(crate) enum HookLookup {
    /// The navigator has not resolved its hooks yet.
    Unresolved,
    /// The hooks are resolved; `None` when none of this route's kind is in
    /// scope.
    Resolved(Option<AdoptedTransition>),
}

/// What a route installed before its navigator resolved the page-transition
/// hooks does with the hook of its kind, once there is one.
type Adoption = Box<dyn FnOnce(Option<AdoptedTransition>)>;

/// A route waiting for the navigator to resolve its page-transition hooks.
struct AwaitingAdoption {
    group: TransitionGroup,
    adopt: Adoption,
}

impl RouteRegistries {
    /// Take the overlay entries of `routes` out of the registry, then remove
    /// each from its overlay with the registry's lock released: an entry's
    /// builder may own captures whose `Drop` is user code. Each removal runs,
    /// and each entry retires, through `failure`, which holds the first
    /// failure.
    pub(crate) fn retire_entries(
        &self,
        routes: &[RouteId],
        failure: &mut flui_foundation::panic::FirstPanic,
    ) {
        let removed: Vec<OverlayEntry> = {
            let mut entries = self.entries.borrow_mut();
            routes.iter().filter_map(|id| entries.remove(id)).collect()
        };
        for entry in removed {
            if entry.is_attached() {
                failure.contain(|| entry.remove());
            }
            failure.retire(entry);
        }
    }

    pub(crate) fn new() -> Self {
        Self {
            closed: Cell::new(false),
            peers: super::lifecycle::Terminal::new(Rc::new(
                super::lifecycle::TerminalMap::default(),
            )),
            entries: super::lifecycle::Terminal::new(Rc::new(
                super::lifecycle::TerminalMap::default(),
            )),
            subtrees: super::lifecycle::Terminal::new(Rc::new(
                super::lifecycle::TerminalMap::default(),
            )),
            modals: super::lifecycle::Terminal::new(Rc::new(
                super::lifecycle::TerminalMap::default(),
            )),
            pop_pacing: super::lifecycle::Terminal::new(Rc::new(
                super::lifecycle::TerminalMap::default(),
            )),
            transition_hooks: RefCell::new(None),
            awaiting_hooks: super::lifecycle::TerminalVec::default(),
            page_generation: Cell::new(0),
            writer: RefCell::new(None),
        }
    }

    /// Move the page generation, so every route builds its page again on its
    /// entry's next build, and mark every entry for that build. The entries
    /// are cloned out first: a build that runs from the mark never finds the
    /// map borrowed.
    pub(crate) fn rebuild_pages(&self) {
        let generation = self
            .page_generation
            .get()
            .checked_add(1)
            .expect("BUG: a navigator outlived 2^64 rebuilds of its pages");
        self.page_generation.set(generation);
        let entries: Vec<OverlayEntry> = self.entries.borrow().values().cloned().collect();
        for entry in entries {
            entry.mark_needs_build();
        }
    }

    pub(crate) fn close(&self) {
        self.closed.set(true);
    }

    /// Mark the hooks unresolved, so a route installed while the navigator
    /// re-reads them (a builder's `duration` may push) waits for the new ones
    /// instead of adopting the outgoing ones. The outgoing builders are
    /// retired with no borrow held: a builder's `Drop` is user code.
    pub(crate) fn suspend_transition_hooks(&self) {
        let outgoing = self.transition_hooks.borrow_mut().take();
        drop(outgoing);
    }

    /// Resolve the hooks routes adopt, and hand each route that installed
    /// while they were unresolved the hook of its kind. Nothing is locked
    /// while the outgoing builders retire or a route adopts.
    pub(crate) fn set_transition_hooks(&self, hooks: AdoptedTransitions) {
        let (outgoing, waiting) = {
            let mut slot = self.transition_hooks.borrow_mut();
            let outgoing = slot.replace(hooks);
            let waiting = std::mem::take(&mut *self.awaiting_hooks.borrow_mut());
            (outgoing, waiting)
        };
        drop(outgoing);
        for AwaitingAdoption { group, adopt } in waiting {
            adopt(self.resolved_transition(group));
        }
    }

    /// The hook of `group`'s kind, `None` when none is in scope or the hooks
    /// are unresolved.
    fn resolved_transition(&self, group: TransitionGroup) -> Option<AdoptedTransition> {
        let hooks = self.transition_hooks.borrow_mut();
        let hooks = hooks.as_ref()?;
        match group {
            TransitionGroup::Page => hooks.page(),
            TransitionGroup::Default => hooks.popup(),
        }
    }
}

impl Drop for RouteRegistries {
    fn drop(&mut self) {
        let peers = self.peers.withdraw();
        let entries = self.entries.withdraw();
        let subtrees = self.subtrees.withdraw();
        let modals = self.modals.withdraw();
        let pop_pacing = self.pop_pacing.withdraw();
        // The hooks own user builders; `AdoptedTransitions` retires each slot on
        // its own, so a panicking builder `Drop` cannot reach the other slot.
        let hooks = self.transition_hooks.get_mut().take();
        let writer = self.writer.get_mut().take();
        drop((peers, entries, subtrees, modals, pop_pacing));
        drop(hooks);
        drop(writer);
    }
}

/// An owned, `'static` capability, pre-bound to one [`RouteId`].
///
/// A route can only ever drive *itself*: the id is baked in at construction, so
/// no route can finalize another. Cloneable, but owner-local: the wake callback
/// reaches the owning navigator.
///
/// Inert once the navigator is gone: the `wake` closure holds a `Weak`, and a
/// queued command for a route that no longer exists is dropped on drain.
pub(crate) struct RouteBinding {
    route: RouteId,
    queue: Weak<RefCell<VecDeque<RouteCommand>>>,
    /// Applies the queue if the history is not currently locked. See *Correction 1*.
    wake: super::lifecycle::Terminal<Rc<dyn Fn()>>,
    /// The navigator's clock. A cell because `NavigatorState::init_state`
    /// resolves it after the handle (and therefore any seeded binding) exists.
    animation_registry: Weak<RefCell<Option<AnimationRegistry>>>,
    /// The navigator's `RouteId`-keyed maps, each in its own cell — a
    /// different one from the history's, so a route may consult them from inside a
    /// flush.
    registries: Weak<RouteRegistries>,
}

impl Clone for RouteBinding {
    fn clone(&self) -> Self {
        Self {
            route: self.route,
            queue: self.queue.clone(),
            wake: super::lifecycle::Terminal::new(Rc::clone(&self.wake)),
            animation_registry: self.animation_registry.clone(),
            registries: self.registries.clone(),
        }
    }
}

impl Drop for RouteBinding {
    fn drop(&mut self) {
        drop(self.wake.withdraw());
    }
}

impl RouteBinding {
    pub(crate) fn new(
        route: RouteId,
        queue: RouteCommandQueue,
        wake: Rc<dyn Fn()>,
        animation_registry: RouteAnimationRegistry,
        registries: Rc<RouteRegistries>,
    ) -> Self {
        Self {
            route,
            queue: Rc::downgrade(&queue),
            wake: super::lifecycle::Terminal::new(wake),
            animation_registry: Rc::downgrade(&animation_registry),
            registries: Rc::downgrade(&registries),
        }
    }

    fn active_registries(&self) -> Option<Rc<RouteRegistries>> {
        self.registries
            .upgrade()
            .filter(|owner| !owner.closed.get())
    }

    /// This route's overlay entry, or `None` before it is installed.
    ///
    /// Cloned **out** of the map, so the caller never holds the `entries` lock
    /// while touching the overlay.
    fn entry(&self) -> Option<OverlayEntry> {
        let registries = self.active_registries()?;
        registries.entries.borrow().get(&self.route).cloned()
    }

    /// Set whether this route's overlay entry is opaque.
    pub(crate) fn set_entry_opaque(&self, opaque: bool) {
        if let Some(entry) = self.entry() {
            entry.set_opaque(opaque);
        }
    }

    /// Set whether this route's overlay entry maintains its state while hidden.
    pub(crate) fn set_entry_maintain_state(&self, maintain_state: bool) {
        if let Some(entry) = self.entry() {
            entry.set_maintain_state(maintain_state);
        }
    }

    /// The press the callback that runs now answers: what a route it pushes was opened by.
    pub(crate) fn answered_press(&self) -> Option<PressId> {
        let registries = self.active_registries()?;
        registries.writer.borrow().as_ref()?.answered_press()
    }

    /// The navigator's page generation (`RouteRegistries::rebuild_pages`), or
    /// 0 once the navigator is gone.
    pub(crate) fn page_generation(&self) -> u64 {
        self.active_registries()
            .map_or(0, |registries| registries.page_generation.get())
    }

    /// Rebuild **this route's** overlay entry, not the navigator.
    ///
    /// Two callers: `ModalRoute::changed_internal_state`, whose caller is
    /// `ModalHandle::set_offstage` (the `HeroController` seam), when the route
    /// goes on or off stage; and a dismissible route's `ModalRoute::did_pop`,
    /// so its barrier stops publishing its node.
    pub(crate) fn mark_entry_needs_build(&self) {
        if let Some(entry) = self.entry() {
            entry.mark_needs_build();
        }
    }

    /// The page-transition hook a route of `group` adopts at install: the
    /// page slot for [`TransitionGroup::Page`], the popup slot otherwise.
    pub(crate) fn page_transition(&self, group: TransitionGroup) -> HookLookup {
        let Some(registries) = self.active_registries() else {
            return HookLookup::Resolved(None);
        };
        let hooks = registries.transition_hooks.borrow_mut();
        match hooks.as_ref() {
            None => HookLookup::Unresolved,
            Some(hooks) => HookLookup::Resolved(match group {
                TransitionGroup::Page => hooks.page(),
                TransitionGroup::Default => hooks.popup(),
            }),
        }
    }

    /// Have `adopt` called with the hook of `group`'s kind once the navigator
    /// resolves its hooks: at once when it already has. For a route installed
    /// before its navigator mounted, or while it re-reads the hooks.
    pub(crate) fn await_page_transition(
        &self,
        group: TransitionGroup,
        adopt: impl FnOnce(Option<AdoptedTransition>) + 'static,
    ) {
        let Some(registries) = self.active_registries() else {
            return;
        };
        let hooks = registries.transition_hooks.borrow_mut();
        if hooks.is_none() {
            registries
                .awaiting_hooks
                .borrow_mut()
                .push(AwaitingAdoption {
                    group,
                    adopt: Box::new(adopt),
                });
            return;
        }
        drop(hooks);
        adopt(registries.resolved_transition(group));
    }

    /// The navigator's clock, if it has one.
    pub(crate) fn animation_registry(&self) -> Option<AnimationRegistry> {
        let _authority = self.active_registries()?;
        self.animation_registry.upgrade()?.borrow().clone()
    }

    /// Publish this route's primary animation so the route below can drive its
    /// `secondary_animation` from it.
    pub(crate) fn publish_peer(&self, peer: TransitionPeer) {
        let Some(registries) = self.active_registries() else {
            drop(super::lifecycle::Terminal::new(peer));
            return;
        };
        let _prev = registries.peers.borrow_mut().insert(self.route, peer);
    }

    /// Withdraw it. Called from `dispose`; a peer that outlives its controller
    /// would hand out a disposed animation.
    pub(crate) fn withdraw_peer(&self) {
        let Some(registries) = self.active_registries() else {
            return;
        };
        let _prev = registries.peers.borrow_mut().remove(&self.route);
    }

    /// Publish where this route's page subtree *will* live.
    ///
    /// The cell is registered at `install()`, before the page has ever been built,
    /// and resolves to `None` until it mounts. See `subtree.rs`.
    pub(crate) fn publish_subtree(&self, subtree: RouteSubtreeCell) {
        let Some(registries) = self.active_registries() else {
            drop(super::lifecycle::Terminal::new(subtree));
            return;
        };
        let _prev = registries.subtrees.borrow_mut().insert(self.route, subtree);
    }

    /// Withdraw it. Called from `dispose`; a registry entry that outlives its route
    /// would let `HeroController` resolve a disposed route's subtree.
    pub(crate) fn withdraw_subtree(&self) {
        let Some(registries) = self.active_registries() else {
            return;
        };
        let _prev = registries.subtrees.borrow_mut().remove(&self.route);
    }

    /// Publish this route's `offstage` control, the handle `HeroController`
    /// uses.
    pub(crate) fn publish_modal(&self, modal: ModalHandle) {
        let Some(registries) = self.active_registries() else {
            drop(super::lifecycle::Terminal::new(modal));
            return;
        };
        let _prev = registries.modals.borrow_mut().insert(self.route, modal);
    }

    /// Withdraw it. A disposed route must not be forced offstage.
    pub(crate) fn withdraw_modal(&self) {
        let Some(registries) = self.active_registries() else {
            return;
        };
        let _prev = registries.modals.borrow_mut().remove(&self.route);
    }

    /// Consume this route's one-shot [`PopPacing`] override, if the navigator
    /// set one immediately before this pop — see `navigator.rs`'s `pop_paced`.
    /// `None` means "pop normally": the route's own default reverse pacing.
    pub(crate) fn take_pop_pacing(&self) -> Option<PopPacing> {
        let registries = self.active_registries()?;
        registries.pop_pacing.borrow_mut().remove(&self.route)
    }

    /// The route this binding drives. Every other capability on this type is
    /// already pre-bound to this id; a back-gesture detector needs the id
    /// itself, to bind a drag to the specific route it started on
    /// (`navigator.rs`'s `pop_paced`, `back_gesture.rs`).
    pub(crate) fn route_id(&self) -> RouteId {
        self.route
    }

    /// The peer for `route`, or `None` when it is not a transition route.
    pub(crate) fn peer(&self, route: RouteId) -> Option<TransitionPeer> {
        let registries = self.active_registries()?;
        registries.peers.borrow().get(&route).cloned()
    }

    /// The route is finished; dispose it.
    pub(crate) fn finalize(&self) {
        self.raise(RouteCommand::Finalize(self.route));
    }

    fn raise(&self, command: RouteCommand) {
        let Some(_authority) = self.active_registries() else {
            return;
        };
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        queue.borrow_mut().push_back(command);
        // Outside a flush this applies and flushes now; inside one it is a no-op
        // and the running flush drains the queue before returning.
        (self.wake)();
    }
}

impl fmt::Debug for RouteBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteBinding")
            .field("route", &self.route.get())
            .field(
                "pending",
                &self.queue.upgrade().map(|queue| queue.borrow().len()),
            )
            .finish_non_exhaustive()
    }
}

/// The cell a route hands the navigator so it can receive its own navigator
/// capability before it is pushed.
///
/// **Public but opaque.** A route type stores one, exposes it through
/// [`NavigatorRoute::binding_slot`], and can do nothing else with it: the
/// `RouteBinding` inside is `pub(crate)` and there is no accessor. This is how an
/// animated route gets a navigator capability without that binding — which can
/// finalize and dispose routes — becoming public.
///
/// [`NavigatorRoute::binding_slot`]: super::overlay_route::NavigatorRoute::binding_slot
#[derive(Clone, Default)]
pub struct RouteBindingSlot {
    inner: Rc<RefCell<Option<RouteBinding>>>,
    /// The transition family of the framework route that owns this slot, or
    /// `None` for a slot a third-party route constructed itself. Written only
    /// by the crate's `TransitionRoute`, so a route outside this crate cannot
    /// claim to be a pageless popup: a `Navigator` under a `Router` admits a
    /// route only when this reads `Some(TransitionGroup::Default)`.
    group: Rc<Cell<Option<TransitionGroup>>>,
}

impl RouteBindingSlot {
    /// An empty slot. A route creates one in its constructor.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the navigator has filled this slot — i.e. the route is pushed.
    #[must_use]
    pub fn is_bound(&self) -> bool {
        self.inner.borrow().is_some()
    }

    /// Filled by `NavigatorHandle::push` / `seed_initial`, before `install()`.
    pub(crate) fn fill(&self, binding: RouteBinding) {
        let _prev = self.inner.borrow_mut().replace(binding);
    }

    /// The binding, cloned out. `None` for a route that was never pushed, which
    /// is what makes every capability call on an unpushed route inert.
    pub(crate) fn get(&self) -> Option<RouteBinding> {
        self.inner.borrow().clone()
    }

    /// Record the owning route's transition family. `TransitionRoute` calls
    /// this at construction and again whenever its family changes.
    pub(crate) fn set_group(&self, group: TransitionGroup) {
        self.group.set(Some(group));
    }

    /// The owning route's transition family; `None` when no framework route
    /// wrote one.
    pub(crate) fn group(&self) -> Option<TransitionGroup> {
        self.group.get()
    }
}

/// Whether the route owning `slot` is a pageless popup: a framework transition
/// route in [`TransitionGroup::Default`] (`PopupRoute`). A `Navigator` driven by
/// a `Router` admits these through its facade and refuses every other route —
/// a `PageRoute` (`TransitionGroup::Page`), a slot-less `SimpleRoute`, and a
/// third-party route whose slot no framework route wrote.
pub(crate) fn is_pageless_popup(slot: Option<&RouteBindingSlot>) -> bool {
    slot.and_then(RouteBindingSlot::group) == Some(TransitionGroup::Default)
}

impl fmt::Debug for RouteBindingSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteBindingSlot")
            .field("bound", &self.is_bound())
            .finish()
    }
}
