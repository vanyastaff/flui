//! [`TransitionRoute`] — a route with an entrance and exit animation.
//!
//! **Private.** No `ModalRoute`, no barrier, no `PageRoute`, no
//! public API. The first consumer of the `RouteBinding` seam.
//!
//! # The route drives its own lifecycle
//!
//! The whole type turns on one observation: **the route drives its own lifecycle
//! from an animation status listener**, calling back into the navigator. It is not
//! the navigator that waits on the animation. On `ForwardSettled` the route writes its
//! `opaque` flag to the overlay entry; on `Forward`/`Reverse` it clears it; on
//! `ReverseSettled`, if the route is no longer active, it finalizes itself once.
//!
//! Both callbacks reach the navigator through a `RouteBinding`, which enqueues a
//! `RouteCommand` rather than re-entering the flush (see `binding.rs`
//! *Correction 1*). A zero-duration transition therefore completes *inside* the
//! flush that started it, and settles on that flush's second pass.
//!
//! # Deliberately not implemented here
//!
//! - **`did_replace`'s controller-value inheritance.** It needs the
//!   *replaced* route's controller, and routes are named by `RouteId`; the
//!   `TransitionPeer` registry publishes the primary `Animation`, not the
//!   `AnimationController`. Its only producer would be the `Replace` lifecycle
//!   (a route replacing the one below it), which is not exported.
//!   (`push_replacement` **is** exported, but its `PushReplace` lifecycle runs
//!   `did_push`, a full entrance animation, and never reaches `did_replace`.)
//!   Recorded, not faked.
//! - **Predictive back and platform performance modes.** Platform work.
//!
//! # `did_pop_next` and `completed`
//!
//! An early draft made `did_pop_next` a no-op and skipped the `completed` signal,
//! reasoning that the flush's `did_change_next(None)` would reset the proxy. Both
//! were wrong, and two tests caught it.
//!
//! `did_pop_next` receives the **popped** route, and the secondary is wired to
//! *its* animation. That is the point: the lower route animates back out
//! as the upper one reverses away. And `did_change_next(None)` never arrives —
//! the flush suppresses it precisely because `did_pop_next` already spoke.
//!
//! So the proxy must be released some other way: when the route above completes,
//! guarded by a check that the proxy still points at it so a stale disposal cannot
//! clobber a newer parent. [`CompletedSignal`] is that channel — private,
//! synchronous, and added only because the contract demanded it.

// `TransitionRoute` is private and reached only through `ModalRoute` and,
// above it, the public `PageRoute` / `PopupRoute`. Every item is reachable from
// a public route, or is built only for tests and re-exported to the integration
// tests by `crate::__test_access` (ADR-0083 §4).

use std::rc::Rc;
use std::time::Duration;
use std::{fmt, marker::PhantomData};

use flui_animation::{
    Animation, AnimationController, AnimationStatus, AnimationSwitch, DrivenController,
    ProxyAnimation, UNIT_END_ANIMATION, UNIT_START_ANIMATION,
};
use flui_foundation::ChangeNotifier;
use std::cell::{Cell, RefCell};

use super::binding::{
    CompletedSignal, RouteBindingSlot, TransitionGroup, TransitionOwner, TransitionPeer,
};
use super::overlay_route::{NavigatorRoute, RouteContentBuilder};
use super::route::{PushCompletion, Route, RouteId, RouteSettings};

/// The normalized start value a `secondary_animation` rests at.
pub(crate) fn unit_start_animation() -> std::rc::Rc<dyn Animation<f64>> {
    Rc::new(UNIT_START_ANIMATION)
}

/// The normalized end value an offstage `ModalRoute` presents as its primary animation.
pub(crate) fn unit_end_animation() -> std::rc::Rc<dyn Animation<f64>> {
    Rc::new(UNIT_END_ANIMATION)
}

/// What the `secondary_animation` proxy currently points at.
enum SecondaryParent {
    /// No route above, or it cannot be coordinated; the proxy rests at zero.
    Resting,
    /// Pointed straight at the next route's primary animation.
    Direct(RouteId),
    /// Mid-hop: an [`AnimationSwitch`] is proxying from the old train to `target`.
    Hopping {
        target: RouteId,
        switch: AnimationSwitch,
    },
}

impl SecondaryParent {
    /// The animation currently *driving* the proxy, unwrapping a hopper.
    fn current_train(
        &self,
        proxy: &ProxyAnimation<f64>,
    ) -> Option<std::rc::Rc<dyn Animation<f64>>> {
        match self {
            Self::Resting => None,
            Self::Direct(_) => Some(proxy.parent()),
            Self::Hopping { switch, .. } => Some(switch.current()),
        }
    }
}

/// State shared between the route and its animation status listener.
///
/// The listener owns its status queue and wake handle. The route processes the
/// queued statuses through this shared owner-local state.
struct TransitionInner {
    controller: RefCell<Option<DrivenController>>,
    status_subscription: RefCell<Option<flui_foundation::Subscription>>,
    disposed: Cell<bool>,
    binding: super::lifecycle::Terminal<RouteBindingSlot>,
    /// Statuses reported by the animation listener, awaiting
    /// owner-local application.
    pending_statuses: Rc<RefCell<Vec<AnimationStatus>>>,
    /// Data-only owner wake for status changes that do not produce a value tick,
    /// e.g. `reverse()` from 1.0. `ModalRoute` points this at the same relay that
    /// its `ModalScope` listens to.
    status_wake: RefCell<Option<Rc<ChangeNotifier>>>,

    /// The proxy handed to the route *below* this one is **this** route's
    /// secondary; the primary is the controller, unproxied. Only the secondary
    /// animation is a `ProxyAnimation`.
    secondary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
    secondary_parent: RefCell<SecondaryParent>,

    /// Set once the route is popped: a popped route is no longer active, which is
    /// the half that matters to the status handler's `ReverseSettled` guard.
    popped: Cell<bool>,
    /// Whether the pop has already been finalized.
    pop_finalized: Cell<bool>,

    /// Whether the route obscures the ones below **once its entrance transition
    /// completes**. `PageRoute` sets `true`, `PopupRoute` `false`. Defaults to
    /// `false`, the conservative value: nothing is skipped unless a route asks.
    opaque: Cell<bool>,

    /// Fired in `dispose`. The route **below** listens on it to release its
    /// secondary proxy.
    completed: super::lifecycle::Terminal<Rc<CompletedSignal>>,

    /// How many times the status listener raised `finalize()`. Test-facing: the
    /// `pop_finalized` guard is what keeps this at one, and nothing else observes
    /// it, since the `finalize` command is idempotent. Compiled into every build so the route has one
    /// layout whether or not the integration tests link it (ADR-0083 §4).
    finalize_calls: Cell<usize>,
}

impl Drop for TransitionInner {
    fn drop(&mut self) {
        let controller = self.controller.get_mut().take();
        let subscription = self.status_subscription.get_mut().take();
        let binding = self.binding.withdraw();
        let wake = super::lifecycle::Terminal::new(self.status_wake.get_mut().take());
        let secondary = self.secondary.withdraw();
        let parent = super::lifecycle::Terminal::new(std::mem::replace(
            self.secondary_parent.get_mut(),
            SecondaryParent::Resting,
        ));
        let completed = self.completed.withdraw();
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if let Some(subscription) = subscription {
            subscription.detach_with_recovery(&mut recovery.scope());
        }
        recovery.run(|| drop(controller));
        recovery.retire((binding, wake, secondary, parent, completed));
        recovery.finish();
    }
}

impl TransitionOwner for TransitionInner {
    fn rebind_clock(&self, animation_registry: Option<&flui_animation::AnimationRegistry>) {
        if self.disposed.get() {
            return;
        }
        let outgoing = self.controller.borrow_mut().take();
        let Some(mut owner) = outgoing else {
            return;
        };
        let mut failure = flui_foundation::panic::FirstPanic::new();
        failure.contain(|| {
            if let Err(error) = owner.rebind(animation_registry) {
                tracing::error!(%error, "route animation has no frame clock");
            }
        });
        if !self.disposed.get() && self.controller.borrow().is_none() {
            *self.controller.borrow_mut() = Some(owner);
        } else {
            failure.retire(owner);
        }
        failure.resume();
    }

    fn finish_run(&self) {
        if let Some(controller) = self.controller()
            && let Err(error) = controller.finish()
        {
            tracing::error!(%error, "a route out of sight keeps its transition");
        }
    }
}

impl TransitionInner {
    fn controller(&self) -> Option<AnimationController> {
        self.controller
            .borrow()
            .as_ref()
            .map(|owner| owner.controller().clone())
    }

    /// Whether the route is still active (not yet popped).
    fn is_active(&self) -> bool {
        !self.popped.get()
    }

    /// React to an animation status change.
    fn handle_status_changed(&self, status: AnimationStatus) {
        let Some(binding) = self.binding.get() else {
            return;
        };

        match status {
            AnimationStatus::ForwardSettled => {
                // Publish `opaque` to the route's overlay entry.
                // The entrance settling `pushing` → `idle` is driven by
                // `NavigatorShared::apply` awaiting the `AnimationRunFuture`
                // `did_push` already handed the navigator (ADR-0064), not by
                // this listener — which owns only the opaque flag.
                binding.set_entry_opaque(self.opaque.get());
            }
            AnimationStatus::ReverseSettled
                if !self.is_active() && !self.pop_finalized.replace(true) =>
            {
                self.finalize_calls
                    .set(self.finalize_calls.get().saturating_add(1));
                binding.finalize();
            }
            // A route in motion, or scrubbed directly to `ReverseSettled` while
            // still active, never occludes the routes beneath it.
            AnimationStatus::Forward
            | AnimationStatus::Reverse
            | AnimationStatus::ReverseSettled => {
                binding.set_entry_opaque(false);
            }
        }
    }

    fn drain_pending_statuses(&self) {
        let statuses = std::mem::take(&mut *self.pending_statuses.borrow_mut());
        for status in statuses {
            self.handle_status_changed(status);
        }
    }
}

/// A route whose entrance and exit are animated.
///
/// Private: `TransitionRoute` is not exported until its sign-off gate.
pub struct TransitionRoute<T> {
    settings: RouteSettings,
    builder: super::lifecycle::Terminal<RouteContentBuilder>,
    duration: Duration,
    reverse_duration: Option<Duration>,
    current_result: Option<T>,

    /// Whether this route may coordinate with the route above it; default `true`.
    can_transition_to: bool,
    /// Whether the route below may coordinate with this one; default `true`. Published to
    /// the registry so the route *below* can ask it.
    can_transition_from: bool,
    /// The family this route coordinates transitions with. `PageRoute` sets
    /// [`TransitionGroup::Page`]; everything else stays at the default.
    group: TransitionGroup,

    inner: super::lifecycle::Terminal<Rc<TransitionInner>>,
    _output: PhantomData<fn() -> T>,
}

impl<T> Drop for TransitionRoute<T> {
    fn drop(&mut self) {
        let settings = super::lifecycle::Terminal::new(std::mem::take(&mut self.settings));
        let builder = self.builder.withdraw();
        let result = super::lifecycle::Terminal::new(self.current_result.take());
        let inner = self.inner.withdraw();
        drop((settings, builder, result, inner));
    }
}

impl<T> TransitionRoute<T> {
    /// A route showing `builder`, entering and leaving over `duration`.
    pub fn new(
        duration: Duration,
        builder: impl Fn(&dyn flui_view::BuildContext) -> flui_view::BoxedView + 'static,
    ) -> Self {
        let binding = RouteBindingSlot::new();
        binding.set_group(TransitionGroup::Default);
        Self {
            settings: RouteSettings::default(),
            builder: super::lifecycle::Terminal::new(Rc::new(builder)),
            duration,
            reverse_duration: None,
            current_result: None,
            can_transition_to: true,
            can_transition_from: true,
            group: TransitionGroup::Default,
            inner: super::lifecycle::Terminal::new(Rc::new(TransitionInner {
                controller: RefCell::new(None),
                status_subscription: RefCell::new(None),
                disposed: Cell::new(false),
                binding: super::lifecycle::Terminal::new(binding),
                pending_statuses: Rc::new(RefCell::new(Vec::new())),
                status_wake: RefCell::new(None),
                secondary: super::lifecycle::Terminal::new(Rc::new(ProxyAnimation::new(
                    unit_start_animation(),
                ))),
                secondary_parent: RefCell::new(SecondaryParent::Resting),
                popped: Cell::new(false),
                pop_finalized: Cell::new(false),
                opaque: Cell::new(false),
                completed: super::lifecycle::Terminal::new(Rc::new(CompletedSignal::default())),
                finalize_calls: Cell::new(0),
            })),
            _output: PhantomData,
        }
    }

    /// Name the route (its `RouteSettings::name`).
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.settings = RouteSettings::named(name);
        self
    }

    /// The entrance duration. Read once, in `install()`, so a builder may change
    /// it any time before the push.
    pub(crate) fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// The exit duration; defaults to the entrance duration.
    pub(crate) fn reverse_duration(mut self, duration: Duration) -> Self {
        self.reverse_duration = Some(duration);
        self
    }

    /// Set the entrance and exit durations in place, for an adopted ambient
    /// transition. Only meaningful before `install()`, which reads them.
    pub(crate) fn adopt_durations(
        &mut self,
        duration: Option<Duration>,
        reverse: Option<Duration>,
    ) {
        if let Some(duration) = duration {
            self.duration = duration;
        }
        if reverse.is_some() {
            self.reverse_duration = reverse;
        }
    }

    pub(crate) fn with_current_result(mut self, result: T) -> Self {
        self.current_result = Some(result);
        self
    }

    /// Whether this route may coordinate with the route above; default `true`. No
    /// public route sets it: `PageRoute`'s family restriction is a [`TransitionGroup`], not a bool.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn can_transition_to(mut self, allow: bool) -> Self {
        self.can_transition_to = allow;
        self
    }

    /// Whether the route below may coordinate with this one; default `true`. See
    /// [`can_transition_to`](Self::can_transition_to).
    #[must_use]
    pub fn can_transition_from(mut self, allow: bool) -> Self {
        self.can_transition_from = allow;
        self
    }

    /// The transition family — `PageRoute` coordinates only with other
    /// `PageRoute`s.
    pub(crate) fn group(mut self, group: TransitionGroup) -> Self {
        self.group = group;
        self.inner.binding.set_group(group);
        self
    }

    /// Written to the route's overlay entry when the entrance transition
    /// completes, and cleared while it moves.
    pub(crate) fn opaque(self, opaque: bool) -> Self {
        self.inner.opaque.set(opaque);
        self
    }

    /// Whether the route covers the routes beneath it once its entrance
    /// completes.
    pub(crate) fn is_opaque(&self) -> bool {
        self.inner.opaque.get()
    }

    /// A cloneable view of the route's animation state, obtainable **before** the
    /// route is moved into `NavigatorHandle::push`.
    ///
    /// The controller is created in `install()`, so a caller cannot hold it up
    /// front; the handle resolves it lazily. Test-facing: a unit test drives
    /// the transition by hand through this handle (`set_value`) rather than
    /// awaiting the `AnimationRunFuture` `did_push` returns; awaiting it needs real
    /// elapsed time driven through an `AnimationRegistry`.
    #[must_use]
    pub fn handle(&self) -> TransitionHandle {
        TransitionHandle {
            inner: Rc::clone(&self.inner),
        }
    }

    pub(crate) fn set_status_wake(&self, wake: Rc<ChangeNotifier>) {
        let _prev = self.inner.status_wake.borrow_mut().replace(wake);
    }

    /// Point the secondary animation at the next route's primary animation.
    ///
    /// Reads the next route's `TransitionPeer` (its primary animation and its
    /// `canTransitionFrom`), gates on both predicates, and either points the proxy
    /// straight at it or — when the two animations are at different values and the
    /// target is moving — installs an [`AnimationSwitch`] that hops when they
    /// cross.
    fn update_secondary_animation(&self, next: Option<RouteId>) {
        let Some(binding) = self.inner.binding.get() else {
            return;
        };

        // Coordinate only when the next route is a transition route and both
        // `can_transition_*` predicates allow it. A non-transition route has no
        // peer, and a route of another family never coordinates — see
        // [`TransitionGroup`].
        let target = next.and_then(|id| binding.peer(id).map(|peer| (id, peer)));
        let Some((next_id, peer)) = target.filter(|(_, peer)| {
            self.can_transition_to && peer.can_transition_from && peer.group == self.group
        }) else {
            self.set_secondary(SecondaryParent::Resting, unit_start_animation());
            return;
        };

        let mut parent = self.inner.secondary_parent.borrow_mut();

        // Already pointed at this route (directly, or as a hop target): nothing to do.
        match &*parent {
            SecondaryParent::Direct(id) | SecondaryParent::Hopping { target: id, .. }
                if *id == next_id =>
            {
                return;
            }
            _ => {}
        }

        let current_train = parent.current_train(&self.inner.secondary);
        let next_animation = Rc::clone(peer.animation());

        // Jump when the two trains are at the same value or the next one is not moving.
        //
        // Train movement follows the published direction. A controller's
        // `is_animating` reports run ownership, including a paused run, so it
        // cannot decide whether these two trains are currently converging.
        let is_moving = matches!(
            next_animation.status(),
            AnimationStatus::Forward | AnimationStatus::Reverse
        );
        let jump = match &current_train {
            None => true,
            Some(train) => train.value() == next_animation.value() || !is_moving,
        };

        let (previous, new_secondary): (SecondaryParent, Rc<dyn Animation<f64>>) = if jump {
            let previous = std::mem::replace(&mut *parent, SecondaryParent::Direct(next_id));
            (previous, Rc::clone(&next_animation))
        } else {
            let train = current_train.expect("jump == false implies a current train");
            // Weak: the proxy parents this switch, so a strong capture would form
            // `proxy -> switch -> callback -> proxy` and outlive a route dropped
            // without `dispose`.
            let inner_weak = Rc::downgrade(&self.inner);
            let target_for_hop = super::lifecycle::Terminal::new(Rc::clone(&next_animation));
            let switch = AnimationSwitch::new(train, Some(Rc::clone(&next_animation)))
                // On the switch: transition `secondary_parent` to `Direct`,
                // point the proxy directly at the target, and dispose the hopper.
                .on_switched(move || {
                    let Some(inner) = inner_weak.upgrade() else {
                        return;
                    };
                    let completed_switch = {
                        let mut parent = inner.secondary_parent.borrow_mut();
                        if matches!(&*parent, SecondaryParent::Hopping { target, .. } if *target == next_id)
                        {
                            match std::mem::replace(&mut *parent, SecondaryParent::Direct(next_id))
                            {
                                SecondaryParent::Hopping { switch, .. } => Some(switch),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    };
                    if let Some(switch) = completed_switch {
                        inner.secondary.set_parent(Rc::clone(&target_for_hop));
                        switch.dispose();
                    }
                });
            let previous = std::mem::replace(
                &mut *parent,
                SecondaryParent::Hopping {
                    target: next_id,
                    switch: switch.clone(),
                },
            );
            (previous, Rc::new(switch) as Rc<dyn Animation<f64>>)
        };

        // Release the `secondary_parent` borrow before `ProxyAnimation::set_parent`
        // invokes user listeners (which may re-enter this route).
        drop(parent);
        self.inner.secondary.set_parent(new_secondary);
        if let SecondaryParent::Hopping { switch, .. } = previous {
            switch.dispose();
        }

        // Release the reference when the route above is disposed, but only if we
        // are still pointing at it — a stale disposal must not clobber a newer parent.
        let inner = Rc::downgrade(&self.inner);
        peer.completed.on_completed(Rc::new(move || {
            let Some(inner) = inner.upgrade() else { return };
            let mut parent = inner.secondary_parent.borrow_mut();
            let still_ours = matches!(
                &*parent,
                SecondaryParent::Direct(id) | SecondaryParent::Hopping { target: id, .. }
                    if *id == next_id
            );
            if !still_ours {
                return;
            }
            let previous = std::mem::replace(&mut *parent, SecondaryParent::Resting);
            drop(parent);
            inner.secondary.set_parent(unit_start_animation());
            if let SecondaryParent::Hopping { switch, .. } = previous {
                switch.dispose();
            }
        }));
    }

    fn set_secondary(&self, kind: SecondaryParent, animation: std::rc::Rc<dyn Animation<f64>>) {
        let previous = std::mem::replace(&mut *self.inner.secondary_parent.borrow_mut(), kind);
        self.inner.secondary.set_parent(animation);
        if let SecondaryParent::Hopping { switch, .. } = previous {
            switch.dispose();
        }
    }
}

/// A cloneable view of a [`TransitionRoute`]'s animation state.
#[derive(Clone)]
pub struct TransitionHandle {
    inner: Rc<TransitionInner>,
}

impl fmt::Debug for TransitionHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionHandle").finish_non_exhaustive()
    }
}

impl TransitionHandle {
    /// The controller driving the route's **primary** animation, once `install`
    /// has created it.
    #[must_use]
    pub fn controller(&self) -> Option<AnimationController> {
        self.inner.controller()
    }

    /// The controller, erased. The fixed normalized start value before `install()` —
    /// a route that is not yet pushed has no controller.
    pub(crate) fn primary_animation(&self) -> std::rc::Rc<dyn Animation<f64>> {
        match self.controller() {
            Some(controller) => Rc::new(controller) as std::rc::Rc<dyn Animation<f64>>,
            None => unit_start_animation(),
        }
    }

    /// Whether the route has not popped. A pushed route's animation runs
    /// forward or rests completed until `did_pop` reverses it, so this is the
    /// edge Flutter's barrier reads as `animation.isForwardOrCompleted`.
    pub(crate) fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    /// Whether the route covers the routes beneath it once its entrance
    /// completes.
    pub(crate) fn is_opaque(&self) -> bool {
        self.inner.opaque.get()
    }

    /// This route's navigator capability, once it is pushed.
    pub(crate) fn binding(&self) -> Option<super::binding::RouteBinding> {
        self.inner.binding.get()
    }

    /// Apply animation statuses captured by the data-plane listener.
    ///
    /// This is owner-local by construction: callers are route/modal build paths
    /// or tests explicitly entering the owner scope. The status listener records
    /// transitions; these callers apply their route and overlay consequences.
    pub fn drain_pending_statuses(&self) {
        self.inner.drain_pending_statuses();
    }

    /// The secondary animation: a `ProxyAnimation` resting at the
    /// fixed normalized start value.
    #[must_use]
    pub fn secondary_animation(&self) -> Rc<ProxyAnimation<f64>> {
        Rc::clone(&self.inner.secondary)
    }

    /// Whether the pop has already been finalized.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn is_pop_finalized(&self) -> bool {
        self.inner.pop_finalized.get()
    }

    /// How many times the status listener raised `finalize()`.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn finalize_calls(&self) -> usize {
        self.inner.finalize_calls.get()
    }

    /// Whether the secondary proxy rests at zero without a coordinated route above.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn secondary_is_resting(&self) -> bool {
        matches!(
            &*self.inner.secondary_parent.borrow_mut(),
            SecondaryParent::Resting
        )
    }

    /// Whether the secondary proxy is mid-hop (an `AnimationSwitch` is installed).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn secondary_is_hopping(&self) -> bool {
        matches!(
            &*self.inner.secondary_parent.borrow_mut(),
            SecondaryParent::Hopping { .. }
        )
    }
}

impl<T> fmt::Debug for TransitionRoute<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionRoute")
            .field("name", &self.settings.name.as_deref())
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

impl<T: 'static> Route for TransitionRoute<T> {
    type Output = T;

    fn settings(&self) -> &RouteSettings {
        &self.settings
    }

    fn current_result(&mut self) -> Option<T> {
        self.current_result.take()
    }

    /// Finished when the controller is dismissed and the pop is not yet finalized.
    ///
    /// False while the exit transition runs, so `handle_pop` leaves the entry in
    /// `Popping` and the overlay entry alive. True when the controller was
    /// **already** dismissed at pop time (the Cupertino dismiss gesture), which
    /// finalizes synchronously; `pop_finalized` then stops the status listener
    /// finalizing a second time.
    fn finished_when_popped(&self) -> bool {
        let dismissed = self
            .inner
            .controller()
            .as_ref()
            .is_some_and(|controller| controller.status().is_reverse_settled());
        dismissed && !self.inner.pop_finalized.get()
    }

    /// Create the controller, attach the status listener, then let the overlay
    /// entry be created.
    ///
    /// The controller is created **here**, not in the constructor, which is what
    /// lets a route be constructed before it has a navigator.
    fn install(&mut self) {
        debug_assert!(
            self.inner.binding.is_bound(),
            "BUG: a TransitionRoute must be bound before install — \
             `NavigatorHandle::push` fills its `RouteBindingSlot` first"
        );

        let animation_registry = self
            .inner
            .binding
            .get()
            .and_then(|binding| binding.animation_registry());
        let owner = AnimationController::builder(self.duration)
            .debug_label("TransitionRoute")
            .build_on(animation_registry.as_ref());
        let controller = owner.controller().clone();
        if let Some(reverse) = self.reverse_duration {
            controller.set_reverse_duration(reverse);
        }

        let pending_statuses = Rc::clone(&self.inner.pending_statuses);
        let status_wake = self.inner.status_wake.borrow().clone();
        let subscription = controller.listen_status(std::rc::Rc::new(move |status| {
            pending_statuses.borrow_mut().push(status);
            if let Some(wake) = &status_wake {
                wake.notify_listeners();
            }
        }));
        let outgoing_subscription = self
            .inner
            .status_subscription
            .borrow_mut()
            .replace(subscription);
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if let Some(subscription) = outgoing_subscription {
            subscription.detach_with_recovery(&mut recovery.scope());
        }

        // Publish the primary animation so the route below can coordinate.
        if let Some(binding) = self.inner.binding.get() {
            let transition: Rc<dyn TransitionOwner> = Rc::<TransitionInner>::clone(&self.inner);
            binding.publish_peer(TransitionPeer {
                animation: Some(Rc::new(controller.clone()) as std::rc::Rc<dyn Animation<f64>>),
                can_transition_from: self.can_transition_from,
                group: self.group,
                completed: super::lifecycle::Terminal::new(Rc::clone(&self.inner.completed)),
                owner: Rc::downgrade(&transition),
            });

            // A controller that installs already completed never fires a status
            // change, so the status listener would never write `opaque`.
            if controller.status().is_forward_settled() {
                binding.set_entry_opaque(self.inner.opaque.get());
            }
        }

        let outgoing = self.inner.controller.borrow_mut().replace(owner);
        recovery.run(|| drop(outgoing));
        recovery.finish();
    }

    /// Drive the controller forward and hand the navigator the resulting future.
    ///
    /// `forward()`'s only error is
    /// [`AnimationError::Disposed`](flui_animation::AnimationError::Disposed),
    /// which cannot occur here: `dispose()` `take()`s `self.inner.controller` before
    /// disposing it, and `did_push` cannot run after a route's own `dispose`
    /// (the flush that pushes a route always precedes the flush that could
    /// ever dispose it). Both failure shapes — no controller at all, or a
    /// disposed one — are therefore the same internal invariant, not two
    /// postures: one `expect`, not an `expect` plus a silently-degrading
    /// `error!` arm nothing can reach or test.
    fn did_push(&mut self) -> PushCompletion {
        let controller = self.inner.controller()
            .expect("BUG: install() runs before did_push and nothing disposes the controller before the push");
        let future = controller
            .forward()
            .expect("BUG: install() runs before did_push and nothing disposes the controller before the push");
        PushCompletion::Animating(future)
    }

    /// Jump to the end, no animation.
    fn did_add(&mut self) {
        if let Some(controller) = self.inner.controller() {
            let _ = controller.set_value(1.0);
        }
    }

    /// Drive the controller in reverse and consent. The route's `RouteResult` completes **now**, via
    /// `RouteRecord::did_pop`; only its disposal waits for `dismissed`.
    ///
    /// A gesture-driven pop rides its own pacing in here: `pop_paced` (see
    /// `navigator.rs`) publishes a one-shot `PopPacing`
    /// for exactly this route immediately before triggering the pop, and this
    /// is where it is consumed: the back gesture's drag end animates back with its
    /// own duration/curve instead of the route's plain `reverse()`. No pacing
    /// published (the ordinary, programmatic pop) falls back to the plain reverse.
    fn did_pop(&mut self) -> bool {
        self.inner.popped.set(true);
        let pacing = self
            .inner
            .binding
            .get()
            .and_then(|binding| binding.take_pop_pacing());
        if let Some(controller) = self.inner.controller() {
            let _ = match pacing {
                Some(pacing) => pacing.animate_back(&controller),
                None => controller.reverse(),
            };
        }
        true
    }

    /// Re-point the secondary animation at the new next route.
    fn did_change_next(&mut self, next: Option<RouteId>) {
        self.update_secondary_animation(next);
    }

    /// The route above was popped.
    ///
    /// The argument is the **popped** route, and the
    /// secondary is wired to *its* animation on purpose: this route animates back
    /// out as the one above reverses away. It is released when that route
    /// completes — see the module docs.
    fn did_pop_next(&mut self, popped: RouteId) {
        self.update_secondary_animation(Some(popped));
    }

    fn predictive_back_controller(&self) -> Option<AnimationController> {
        self.inner.controller()
    }

    /// Detach the listener, unregister the
    /// clock, drop the peer, and dispose the controller **only if we own it**.
    fn dispose(&mut self) {
        self.inner.disposed.set(true);
        if let Some(binding) = self.inner.binding.get() {
            binding.withdraw_peer();
        }
        // Release every route below that is still proxying our animation, before
        // the controller is disposed under them.
        self.inner.completed.complete();
        self.set_secondary(SecondaryParent::Resting, unit_start_animation());

        let outgoing = self.inner.controller.borrow_mut().take();
        let subscription = self.inner.status_subscription.borrow_mut().take();
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if let Some(subscription) = subscription {
            subscription.detach_with_recovery(&mut recovery.scope());
        }
        recovery.run(|| drop(outgoing));
        recovery.finish();
    }
}

impl<T: 'static> NavigatorRoute for TransitionRoute<T> {
    fn content_builder(&self) -> RouteContentBuilder {
        Rc::clone(&self.builder)
    }

    fn binding_slot(&self) -> Option<&RouteBindingSlot> {
        Some(&self.inner.binding)
    }
}
