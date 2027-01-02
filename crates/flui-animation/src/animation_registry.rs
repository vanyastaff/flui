//! [`AnimationRegistry`]: a shared, restart-aware registry that drives
//! [`AnimationController`]s off a single virtual timeline.
//!
//! A frame driver (each presentation of a UI runtime, deterministic under
//! `flui_testing::host::HeadlessHost`) owns one [`AnimationRegistryDriver`] and calls its
//! [`tick_all`](AnimationRegistryDriver::tick_all) once per frame with the presentation's
//! typed [`FrameTick`]. Controllers reach the registry through the driver's
//! [`AnimationRegistry`] handle, ambiently: in the widget layer an `AnimationRegistryScope`
//! inherited-view hands a clone down a subtree, and an implicitly-animated
//! widget registers its controller in `init_state`. A handle registers, nests
//! and mutes; only the driver ticks, binds and closes (ADR-0382). The registry
//! is not a process-wide singleton, and controllers have no scheduler ticker or
//! wall-clock sampling path.
//!
//! ## Restart-awareness
//!
//! A controller re-zeros its run epoch on every fresh
//! `forward`/`reverse`/`animate_to`/… (it bumps
//! [`AnimationController::run_generation`]). `AnimationRegistry` watches that counter and
//! re-anchors each controller's per-run `t = 0` whenever it advances — so a
//! controller run twice (forward to completion, then reverse) is ticked from the
//! second run's own start instead of snapping to its target on the first frame.

use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::panic::{FailureClass, RecoveryScope};
use flui_foundation::{BuildPhase, ChangeNotifier, ListenerCallback, Subscription};
use slab::Slab;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};

use std::cell::{Cell, RefCell};

use crate::AnimationController;
use crate::animation::{Retirement, Terminal};
use crate::controller::RunStart;
use crate::{AnimationTime, FrameTick};
use std::time::Duration;

mod driver;
mod next_tick;
mod retirement;
mod screen_time;
pub use driver::AnimationRegistryDriver;
pub use next_tick::NextTick;
pub use retirement::AnimationRegistryRetirement;
pub use screen_time::ScreenTime;

/// Opaque identity for one admission to an [`AnimationRegistry`].
///
/// [`AnimationRegistry::attach_child`] returns a token for [`AnimationRegistry::detach_child`].
/// Controller admissions belong to [`crate::DrivenController`] and expose no removal token.
#[derive(Debug, Clone)]
pub struct AnimationRegistration {
    owner: Weak<RefCell<AnimationRegistryInner>>,
    slot: u64,
    key: usize,
}

impl PartialEq for AnimationRegistration {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot && Weak::ptr_eq(&self.owner, &other.owner)
    }
}

impl Eq for AnimationRegistration {}

impl AnimationRegistration {
    pub(crate) fn is_registered(&self) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|owner| owner.borrow().controller(self.slot, self.key).is_some())
    }

    pub(crate) fn activate_and_requires_sample(
        &self,
        probe: &crate::controller::WalkProbe,
    ) -> bool {
        let Some(owner) = self.owner.upgrade() else {
            return false;
        };
        let mut inner = owner.borrow_mut();
        if inner.controller(self.slot, self.key).is_some() {
            inner.active_slots.insert(self.slot, self.key);
        }
        probe.needs_sample(inner.last_tick)
    }

    /// Whether the registry this admission belongs to is building (see
    /// [`AnimationRegistry::is_building`]).
    pub(crate) fn is_building(&self) -> bool {
        self.owner
            .upgrade()
            .is_some_and(|inner| AnimationRegistry { inner }.is_building())
    }

    /// The registry this admission belongs to, while it lives.
    pub(crate) fn registry(&self) -> Option<AnimationRegistry> {
        self.owner
            .upgrade()
            .map(|inner| AnimationRegistry { inner })
    }

    pub(crate) fn owner_is_alive(&self) -> bool {
        self.owner.strong_count() != 0
    }

    pub(crate) fn request_frame(&self, retirement: &mut RecoveryScope<'_>) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let live = {
            let mut inner = owner.borrow_mut();
            let active_tick = inner.active_tick;
            if let Some(registered) = inner.controller_mut(self.slot, self.key) {
                // A run started while this registry is delivering a frame
                // anchors to that frame's timestamp, so an already-visited
                // controller (such as an enclosing scrollable accepting a
                // nested fling residual) advances on the very next frame rather
                // than stalling for an extra zero-elapsed frame.
                if let Some((tick, frame)) = active_tick {
                    let probe = registered.controller.walk_probe();
                    if probe.live_running
                        && probe.generation != registered.last_gen
                        && matches!(probe.start, RunStart::Fresh | RunStart::AtOnce)
                    {
                        let now = tick.time(probe.behavior);
                        registered.last_gen = probe.generation;
                        registered.anchor = RunAnchor::Established {
                            at: now,
                            elapsed: Duration::ZERO,
                        };
                        registered.last_tick = Some(RegistryTick {
                            frame,
                            now,
                            generation: probe.generation,
                            elapsed: Duration::ZERO,
                        });
                    }
                }
                inner.active_slots.insert(self.slot, self.key);
                true
            } else {
                inner.children.iter().any(|child| child.slot == self.slot)
            }
        };
        if live {
            AnimationRegistry::request_frame_from(&owner, retirement);
        }
        retirement.retire(owner);
    }
}

impl Hash for AnimationRegistration {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.owner.as_ptr().hash(state);
        self.slot.hash(state);
    }
}

/// A controller or child could not be admitted to a virtual frame registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AnimationRegistrationError {
    /// The registry permanently consumed its available registration identities.
    #[error("AnimationRegistry registration capacity exhausted")]
    Exhausted,
    /// The owning presentation permanently closed this registry.
    #[error("the animation registry is closed")]
    Closed,
    /// The child already belongs to a live parent, including this parent.
    #[error("AnimationRegistry child already has a parent")]
    AlreadyAttached,
    /// Attaching the child would make an ancestor its own descendant.
    #[error("AnimationRegistry attachment would create a cycle")]
    WouldCycle,
}

/// One registered controller plus the registry's per-run anchor.
///
/// Registration needs no clock reading: the first sample establishes an anchor.
/// `last_gen` identifies the run whose anchor and last dispatched tick are stored.
/// Elapsed arithmetic stays on the clock's integer nanosecond grid, so a run
/// reaches its exact deadline without subtracting rounded floating-point times.
///
/// Keyed by the registration id (the `u64` inside [`AnimationRegistration`]) in
/// [`AnimationRegistryInner::controllers`] rather than carrying its own id, the map key
/// *is* the identity.
struct RegisteredController {
    slot: u64,
    controller: AnimationController,
    anchor: RunAnchor,
    last_gen: u64,
    last_tick: Option<RegistryTick>,
}

impl RegisteredController {
    /// What frame `frame` at `tick` does with this entry: settle it under
    /// the motion policy or an exhausted clock, sample it, or leave it.
    /// Updates the entry's anchor for a new run and records the sampled tick.
    fn step(&mut self, tick: FrameTick, frame: u64) -> RegistryWalkStep {
        // One borrow instead of two: `walk_probe` reads `run_generation` AND
        // `live_running` (which folds in `disposed` — see its own doc) under a
        // single controller borrow.
        let probe = self.controller.walk_probe();
        let now = tick.time(probe.behavior);
        let exhausted = now.as_duration() == Duration::MAX;
        if probe.generation != self.last_gen {
            self.last_gen = probe.generation;
            self.anchor = match (probe.start, self.last_tick) {
                (
                    RunStart::Continue {
                        generation,
                        elapsed,
                    },
                    Some(last),
                ) if frame != u64::MAX
                    && last.frame >= frame.saturating_sub(1)
                    && generation == last.generation =>
                {
                    RunAnchor::Established {
                        at: last.now,
                        // A source failure may leave the published seam
                        // earlier than the dispatched tick.
                        elapsed: last.elapsed.saturating_sub(elapsed),
                    }
                }
                (RunStart::AtOnce, _) => RunAnchor::Ahead,
                _ => RunAnchor::Fresh,
            };
        }
        let resumed = probe.can_resume(tick) && self.controller.resume_motion_run(probe.generation);
        if resumed {
            self.anchor = RunAnchor::Fresh;
            self.last_tick = None;
        }
        if probe.has_run
            && !probe.parked
            && (exhausted
                || (probe.behavior == crate::AnimationBehavior::Normal
                    && tick.policy() == crate::MotionPolicy::Reduce))
        {
            let reason = if exhausted {
                crate::controller::SettleReason::ExhaustedClock
            } else {
                crate::controller::SettleReason::ReducedMotion
            };
            RegistryWalkStep::Settling(self.controller.clone(), probe.generation, reason)
        } else if probe.live_running || resumed {
            let elapsed = self.anchor.elapsed(now, tick.interval(probe.behavior));
            self.last_tick = Some(RegistryTick {
                frame,
                now,
                generation: probe.generation,
                elapsed,
            });
            RegistryWalkStep::Running(self.controller.clone(), elapsed)
        } else if probe.has_run {
            RegistryWalkStep::NotRunning
        } else {
            RegistryWalkStep::Idle
        }
    }
}

#[derive(Clone, Copy)]
struct RegistryTick {
    frame: u64,
    now: AnimationTime,
    generation: u64,
    elapsed: Duration,
}

enum RunAnchor {
    Fresh,
    Resume(Duration),
    /// One frame interval under way in its first frame.
    Ahead,
    Established {
        at: AnimationTime,
        elapsed: Duration,
    },
}

impl RunAnchor {
    /// Where a run that is already on its way stands before its first frame here: `elapsed`, unless
    /// it answers an input and no frame has shown it yet.
    fn resume(controller: &AnimationController, elapsed: Duration) -> Self {
        if elapsed.is_zero() && matches!(controller.walk_probe().start, RunStart::AtOnce) {
            Self::Ahead
        } else {
            Self::Resume(elapsed)
        }
    }

    fn elapsed(&mut self, now: AnimationTime, interval: Duration) -> Duration {
        match *self {
            Self::Fresh => {
                *self = Self::Established {
                    at: now,
                    elapsed: Duration::ZERO,
                };
                Duration::ZERO
            }
            Self::Ahead => {
                *self = Self::Resume(interval);
                self.elapsed(now, interval)
            }
            Self::Resume(elapsed) => {
                *self = Self::Established { at: now, elapsed };
                elapsed
            }
            Self::Established { at, elapsed } => {
                elapsed.saturating_add(now.saturating_duration_since(at))
            }
        }
    }
}

/// A nested registry: a `TickerMode`'s subtree registry, ticked through its
/// parent unless the parent is muted.
struct RegisteredChild {
    slot: u64,
    child: AnimationRegistry,
}

/// Capacity-retaining sorted list of `(slot, slab_key)` pairs for controllers
/// with an active or parked run.
///
/// Replaces `BTreeSet<u64>`: retains its buffer across `1 -> 0 -> 1` active
/// transitions (zero heap churn), pairs each never-reused registration `slot`
/// with its direct `O(1)` `Slab` index, and tracks an `epoch` so `tick_all`
/// steps by `O(1)` slice indexing until a reentrant callback mutates the list.
#[derive(Default)]
pub(super) struct ActiveSlots {
    slots: Vec<(u64, usize)>,
    epoch: u64,
}

impl ActiveSlots {
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(super) fn as_slice(&self) -> &[(u64, usize)] {
        &self.slots
    }

    pub(super) fn insert(&mut self, slot: u64, key: usize) {
        if self.slots.last().is_some_and(|&(last, _)| last < slot) {
            self.slots.push((slot, key));
            self.epoch = self.epoch.wrapping_add(1);
            return;
        }
        if let Err(idx) = self.slots.binary_search_by_key(&slot, |&(s, _)| s) {
            self.slots.insert(idx, (slot, key));
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub(super) fn remove(&mut self, slot: u64) {
        if let Ok(idx) = self.slots.binary_search_by_key(&slot, |&(s, _)| s) {
            self.slots.remove(idx);
            self.epoch = self.epoch.wrapping_add(1);
        }
    }

    pub(super) fn clear(&mut self) {
        if !self.slots.is_empty() {
            self.slots.clear();
            self.epoch = self.epoch.wrapping_add(1);
        }
    }
}

#[derive(Default)]
struct AnimationRegistryInner {
    frame: u64,
    /// Contiguous `Slab` of registered controllers; each entry carries its
    /// never-reused `slot` (`next_id` post-increment) so recycled `Slab` keys
    /// cannot alias withdrawn [`AnimationRegistration`] tokens.
    controllers: Slab<RegisteredController>,
    /// Sorted `(slot, slab_key)` subset of `controllers` that currently have an
    /// active or parked run. Keeps `tick_all`, `has_running`, `has_frame_demand`,
    /// and `gather_demands` `O(active)` with `O(1)` flat-array lookups.
    active_slots: ActiveSlots,
    /// Nested registries — muting applies to a whole *subtree*'s controllers.
    /// Widgets take their `AnimationRegistry` from the ambient `AnimationRegistryScope`, so a
    /// subtree's registry is a child of the one above it and muting is
    /// structural: a muted registry ticks neither its own controllers nor its
    /// children's. A nested unmuted registry cannot re-enable a muted
    /// ancestor, because the ancestor never forwards the tick.
    children: Vec<RegisteredChild>,
    /// Reusable allocation for an entry snapshot. Stored empty: only the active
    /// walk owns child handles, so a detached child is never retained by a cache.
    child_snapshot: Vec<(u64, Terminal<AnimationRegistry>)>,
    parent: Option<AnimationRegistration>,
    /// The build phase of the presentation this registry ticks for, set on
    /// the root; nested registries read their root's.
    build_phase: Option<BuildPhase>,
    /// The device pixel ratio of the presentation this registry ticks for:
    /// the cell its [`AnimationRegistryDriver`] shares with the presentation (ADR-0415
    /// §3), read at each use; a registry without one reads its parent's.
    device_pixel_ratio: Option<Rc<Cell<DevicePixelRatio>>>,
    /// Whether runs on the presentation this registry ticks for move with the frame clock, as
    /// its [`AnimationRegistryDriver`] says; a registry without a word reads its parent's.
    real_time: Option<bool>,
    /// The times of the presentation this registry ticks for; a registry without them reads its
    /// parent's.
    screen_time: Option<Rc<dyn ScreenTime>>,
    /// Told when [`AnimationRegistry::runs_in_real_time`] may answer otherwise than before; made by
    /// the first that listens.
    pace: Option<Rc<ChangeNotifier>>,
    /// Whether `real_time` changed since those that listen were told.
    pace_due: bool,
    request_frame: Option<Rc<dyn Fn()>>,
    next_id: u64,
    closed: bool,
    muted: bool,
    last_tick: Option<FrameTick>,
    /// The `(tick, frame)` currently being delivered by `tick_all_with_retirement`,
    /// `None` between frames. Used so a fresh run started during a frame's
    /// delivery anchors to that frame rather than waiting for the next frame
    /// to establish `elapsed = 0`.
    active_tick: Option<(FrameTick, u64)>,
    /// Backend identity of the ultimate live parent at the last frame. Weak custody
    /// neither retains the old presentation nor permits address reuse to alias it.
    frame_authority: Option<Weak<RefCell<AnimationRegistryInner>>>,
    /// Admission and gate mutations invalidate cached ancestry for active walks.
    /// Saturation disables caching instead of reusing an earlier revision.
    walk_revision: u64,
    /// Set when [`AnimationRegistry::has_running`] found nothing running here or below;
    /// cleared by everything that can start a run: a run's frame request, an
    /// admission, an attach, an unmute and a tick (which resumes parked runs).
    quiet: Cell<bool>,
    /// Controllers [`AnimationRegistry::has_running`] has probed, for the test that pins
    /// the cache.
    #[cfg(test)]
    running_probes: Cell<usize>,
}

/// Borrowed admission chain for one recursive frame delivery. A callback can
/// withdraw or mute any ancestor while a descendant is being sampled.
/// Root revisions cache a successful chain only until its next mutation.
/// `saturated_walk_revisions_revalidate_ancestor_admission` pins the uncached
/// fallback when no fresh revision can be issued.
struct FrameWalk<'a> {
    registry: &'a AnimationRegistry,
    parent: Option<(&'a Self, u64)>,
    authority: &'a Weak<RefCell<AnimationRegistryInner>>,
    validated_revision: Cell<Option<u64>>,
}

impl FrameWalk<'_> {
    #[inline]
    fn has_live_parent(&self) -> bool {
        let Some((parent, slot)) = self.parent else {
            return true;
        };
        let revision = self
            .authority
            .upgrade()
            .map(|root| root.borrow().walk_revision);
        if revision.is_some_and(|revision| {
            revision != u64::MAX && self.validated_revision.get() == Some(revision)
        }) {
            return true;
        }
        let attached = {
            let inner = self.registry.inner.borrow();
            inner.parent.as_ref().is_some_and(|seat| {
                seat.slot == slot
                    && std::ptr::eq(seat.owner.as_ptr(), Rc::as_ptr(&parent.registry.inner))
            })
        };
        let live = attached && parent.is_live();
        if live {
            self.validated_revision.set(revision);
        }
        live
    }

    #[inline]
    fn is_live(&self) -> bool {
        let enabled = {
            let inner = self.registry.inner.borrow();
            !inner.closed && !inner.muted
        };
        enabled && self.has_live_parent()
    }
}

impl AnimationRegistryInner {
    fn reserve_slot(&mut self) -> Option<u64> {
        let next = self.next_id.checked_add(1)?;
        Some(std::mem::replace(&mut self.next_id, next))
    }

    #[inline]
    pub(super) fn controller(&self, slot: u64, key: usize) -> Option<&RegisteredController> {
        self.controllers.get(key).filter(|r| r.slot == slot)
    }

    #[inline]
    pub(super) fn controller_mut(
        &mut self,
        slot: u64,
        key: usize,
    ) -> Option<&mut RegisteredController> {
        self.controllers.get_mut(key).filter(|r| r.slot == slot)
    }

    #[inline]
    fn remove_controller(&mut self, slot: u64, key: usize) -> Option<RegisteredController> {
        if self.controllers.get(key).is_some_and(|r| r.slot == slot) {
            Some(self.controllers.remove(key))
        } else {
            None
        }
    }
}

/// A shared, restart-aware controller registry driven once per frame.
///
/// Cloning an `AnimationRegistry` clones an `Rc`-backed handle: every clone observes the
/// same registry, so the handle an `AnimationRegistryScope` hands to a subtree is the
/// registry its [`AnimationRegistryDriver`] ticks. A handle registers controllers, nests
/// registries and mutes them; it cannot tick, rebind or close a registry.
#[derive(Clone, Default)]
pub struct AnimationRegistry {
    inner: Rc<RefCell<AnimationRegistryInner>>,
}

impl AnimationRegistry {
    /// Create an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// See [`AnimationRegistryDriver::set_frame_requester`].
    pub(crate) fn set_frame_requester(&self, request_frame: Option<Rc<dyn Fn()>>) {
        let outgoing = {
            let mut inner = self.inner.borrow_mut();
            if inner.closed {
                request_frame
            } else {
                std::mem::replace(&mut inner.request_frame, request_frame)
            }
        };
        let mut retirement = Retirement::new();
        if self.has_frame_demand(self.inherited_ancestor_tick()) {
            Self::request_frame_from(&self.inner, &mut retirement.scope());
        }
        retirement.retire(outgoing);
        retirement.finish();
    }

    fn request_frame_from(
        owner: &Rc<RefCell<AnimationRegistryInner>>,
        retirement: &mut RecoveryScope<'_>,
    ) {
        let (request, parent) = {
            let mut inner = owner.borrow_mut();
            // Every run start reaches here; an unmuted owner forwards to its
            // parent below, which clears its own record the same way.
            inner.quiet.set(false);
            if inner.muted {
                return;
            }
            if inner
                .parent
                .as_ref()
                .is_some_and(|parent| !parent.owner_is_alive())
            {
                inner.parent = None;
            }
            (inner.request_frame.clone(), inner.parent.clone())
        };
        if let Some(request) = request {
            retirement.run_classified(FailureClass::Delivery, |_| request());
            retirement.retire_classified(FailureClass::Delivery, request);
        }
        if let Some(parent) = parent {
            parent.request_frame(retirement);
        }
    }

    pub(crate) fn try_register_resuming(
        &self,
        controller: &AnimationController,
        elapsed: Duration,
    ) -> Result<AnimationRegistration, AnimationRegistrationError> {
        self.try_register_with_anchor(controller, RunAnchor::resume(controller, elapsed))
    }

    fn try_register_with_anchor(
        &self,
        controller: &AnimationController,
        anchor: RunAnchor,
    ) -> Result<AnimationRegistration, AnimationRegistrationError> {
        let probe = controller.walk_probe();
        let last_gen = probe.generation;
        let has_run = probe.has_run;
        let mut inner = self.inner.borrow_mut();
        if inner.closed {
            return Err(AnimationRegistrationError::Closed);
        }
        let id = inner
            .reserve_slot()
            .ok_or(AnimationRegistrationError::Exhausted)?;
        let key = inner.controllers.insert(RegisteredController {
            slot: id,
            controller: controller.clone(),
            anchor,
            last_gen,
            last_tick: None,
        });
        if has_run {
            inner.active_slots.insert(id, key);
        }
        let registration = AnimationRegistration {
            owner: Rc::downgrade(&self.inner),
            slot: id,
            key,
        };
        drop(inner);
        self.clear_quiet_chain();
        controller.add_frame_route(registration.clone());
        Ok(registration)
    }

    /// Forget that this registry and its ancestors were found quiet: a run
    /// may now be live below them.
    fn clear_quiet_chain(&self) {
        let mut registry = Some(Rc::clone(&self.inner));
        while let Some(current) = registry {
            let inner = current.borrow();
            inner.quiet.set(false);
            registry = inner.parent.as_ref().and_then(|seat| seat.owner.upgrade());
        }
    }

    /// Remove the controller previously registered under `id`. Idempotent: an
    /// unknown or already-removed id is a no-op.
    pub(crate) fn unregister(&self, id: &AnimationRegistration) {
        if !Weak::ptr_eq(&id.owner, &Rc::downgrade(&self.inner)) {
            return;
        }
        let removed = {
            let mut inner = self.inner.borrow_mut();
            inner.active_slots.remove(id.slot);
            inner.remove_controller(id.slot, id.key)
        };
        // The last controller owner can retire user captures that reenter this
        // registry. Its registration is absent and the guard is released first.
        if let Some(removed) = removed {
            removed.controller.remove_frame_route(id);
            drop(removed);
        }
    }

    /// Nest `child` under this registry: [`AnimationRegistryDriver::tick_all`] forwards
    /// to it — unless this registry is [`muted`](Self::set_muted).
    ///
    /// A registry has at most one live parent. A returned admission refusal
    /// changes neither edge nor registration identity; detach the existing
    /// seat before moving a child. A wake panic after admission withdraws the
    /// new edge under recovery, rather than undoing every callout effect.
    /// A released parent does not prevent a surviving child from attaching again.
    ///
    /// # Errors
    /// Returns [`AnimationRegistrationError::Closed`] if either registry is closed,
    /// [`AnimationRegistrationError::WouldCycle`] for self or ancestor attachment,
    /// [`AnimationRegistrationError::AlreadyAttached`] for a live existing parent,
    /// or [`AnimationRegistrationError::Exhausted`] for permanent identity exhaustion.
    pub fn attach_child(
        &self,
        child: &AnimationRegistry,
    ) -> Result<AnimationRegistration, AnimationRegistrationError> {
        if self.inner.borrow().closed || child.inner.borrow().closed {
            return Err(AnimationRegistrationError::Closed);
        }
        if self.has_ancestor(child) {
            return Err(AnimationRegistrationError::WouldCycle);
        }
        if child
            .inner
            .borrow()
            .parent
            .as_ref()
            .is_some_and(AnimationRegistration::owner_is_alive)
        {
            return Err(AnimationRegistrationError::AlreadyAttached);
        }
        let mut inner = self.inner.borrow_mut();
        let slot = inner
            .reserve_slot()
            .ok_or(AnimationRegistrationError::Exhausted)?;
        inner.children.push(RegisteredChild {
            slot,
            child: child.clone(),
        });
        let registration = AnimationRegistration {
            owner: Rc::downgrade(&self.inner),
            slot,
            key: usize::MAX,
        };
        drop(inner);
        child.invalidate_walks();
        child.inner.borrow_mut().parent = Some(registration.clone());
        self.invalidate_walks();
        self.clear_quiet_chain();
        let mut retirement = Retirement::new();
        let tick = self.effective_tick();
        if child.has_frame_demand(tick) {
            registration.request_frame(&mut retirement.scope());
        }
        let told = !retirement.has_failure();
        if told {
            child.tell_pace(&mut retirement.scope());
        }
        if retirement.has_failure() {
            retirement.run(|| self.detach_child(&registration));
            if told {
                // The others heard of a parent that is gone again.
                child.tell_pace(&mut retirement.scope());
            }
        }
        retirement.finish();
        Ok(registration)
    }

    /// Detach the child registry previously attached under `id`. Idempotent.
    pub fn detach_child(&self, id: &AnimationRegistration) {
        if !Weak::ptr_eq(&id.owner, &Rc::downgrade(&self.inner)) {
            return;
        }
        let removed = {
            let mut inner = self.inner.borrow_mut();
            inner
                .children
                .iter()
                .position(|child| child.slot == id.slot)
                .map(|index| inner.children.remove(index))
        };
        // Removing one child preserves the remaining registration order. Its
        // last controller captures must retire after releasing the parent guard.
        if let Some(removed) = removed {
            self.invalidate_walks();
            let mut child = removed.child.inner.borrow_mut();
            if child.parent.as_ref() == Some(id) {
                child.parent = None;
            }
            drop(child);
            drop(removed);
        }
    }

    /// Whether both handles name the **same** registry (`Rc` identity) — how a
    /// consumer tells "the ambient registry changed" from "same registry, fresh
    /// clone".
    #[must_use]
    pub fn is_same(&self, other: &AnimationRegistry) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// See [`AnimationRegistryDriver::set_build_phase`].
    pub(crate) fn set_build_phase(&self, phase: Option<BuildPhase>) {
        self.inner.borrow_mut().build_phase = phase;
    }

    /// See [`AnimationRegistryDriver::set_device_pixel_ratio`].
    pub(crate) fn set_device_pixel_ratio(&self, ratio: DevicePixelRatio) {
        let mut inner = self.inner.borrow_mut();
        match &inner.device_pixel_ratio {
            Some(cell) => cell.set(ratio),
            None => inner.device_pixel_ratio = Some(Rc::new(Cell::new(ratio))),
        }
    }

    /// See [`AnimationRegistryDriver::share_device_pixel_ratio`].
    pub(crate) fn share_device_pixel_ratio(&self, ratio: Rc<Cell<DevicePixelRatio>>) {
        self.inner.borrow_mut().device_pixel_ratio = Some(ratio);
    }

    /// See [`AnimationRegistryDriver::set_real_time`].
    pub(crate) fn set_real_time(&self, real_time: bool) -> bool {
        let changed = {
            let mut inner = self.inner.borrow_mut();
            let changed = inner.real_time.replace(real_time) != Some(real_time);
            inner.pace_due |= changed;
            changed
        };
        let mut told = Vec::new();
        if changed {
            self.collect_pace(&mut told);
        }
        !told.is_empty()
    }

    /// See [`AnimationRegistryDriver::tell_pace_with_recovery`].
    pub(crate) fn tell_pace_due(&self, retirement: &mut RecoveryScope<'_>) {
        let due = std::mem::take(&mut self.inner.borrow_mut().pace_due);
        if due {
            self.tell_pace(retirement);
        }
    }

    /// Calls `listener` after each change that may alter [`runs_in_real_time`](Self::runs_in_real_time):
    /// of the motion clock's rate or policy, at the start of the presentation's next frame, and at
    /// once of a mute here or above and where this registry or one above it is attached. A motion
    /// stated once and drawn without end by the raster side has no frame of its own to read the
    /// answer in.
    ///
    /// Detaching a registry tells nobody: what runs on it is leaving, or is told as it is attached
    /// again.
    pub fn listen_pace(&self, listener: ListenerCallback) -> Subscription {
        let pace = Rc::clone(self.inner.borrow_mut().pace.get_or_insert_default());
        pace.listen(listener)
    }

    /// Tells those that listen to the pace here and below, with no registry borrowed; one that
    /// fails keeps none of the others from it.
    fn tell_pace(&self, retirement: &mut RecoveryScope<'_>) {
        if !self.has_pace_listeners() {
            return;
        }
        let mut told = Vec::new();
        self.collect_pace(&mut told);
        for pace in told {
            retirement.run(|| pace.notify_listeners());
        }
    }

    fn has_pace_listeners(&self) -> bool {
        let inner = self.inner.borrow();
        if inner.pace.as_ref().is_some_and(|pace| pace.has_listeners()) {
            return true;
        }
        inner
            .children
            .iter()
            .any(|registered| registered.child.has_pace_listeners())
    }

    fn collect_pace(&self, into: &mut Vec<Rc<ChangeNotifier>>) {
        let inner = self.inner.borrow();
        into.extend(inner.pace.clone().filter(|pace| pace.has_listeners()));
        for registered in &inner.children {
            registered.child.collect_pace(into);
        }
    }

    /// Whether a run started here now moves with the frame clock for as long as it states, so
    /// that its whole motion may be stated once as a motion track (ADR-0439 §2): nothing up
    /// the chain is muted or closed, and the presentation's motion clock runs at its own rate
    /// with neither reduced motion nor a scaled duration. `false` for a registry no
    /// presentation drives.
    #[must_use]
    pub fn runs_in_real_time(&self) -> bool {
        self.real_time().unwrap_or(false)
    }

    /// Whether a run started here now gets the ticks its driver gives: nothing up the chain is
    /// muted or closed. A run on a clock that stands still waits where it is.
    #[must_use]
    pub fn is_advancing(&self) -> bool {
        self.real_time().is_some()
    }

    /// Whether the motion clock runs at its own rate; `None` where no tick comes, muted or closed
    /// here or up the chain.
    fn real_time(&self) -> Option<bool> {
        let mut registry = Rc::clone(&self.inner);
        let mut real_time = None;
        loop {
            let parent = {
                let inner = registry.borrow();
                if inner.closed || inner.muted {
                    return None;
                }
                real_time = real_time.or(inner.real_time);
                inner.parent.as_ref().and_then(|seat| seat.owner.upgrade())
            };
            let Some(parent) = parent else {
                return Some(real_time.unwrap_or(false));
            };
            registry = parent;
        }
    }

    /// The device pixel ratio of the presentation this registry ticks for
    /// (ADR-0415 §3), answered in this order:
    ///
    /// - [`DevicePixelRatio::ONE`] when the registry, or the attached
    ///   ancestor it would read from, is closed, whatever its driver set,
    ///   since nothing ticks on it;
    /// - else the ratio its own [`AnimationRegistryDriver`] set;
    /// - else its parent's, while it is attached to that parent, muted or not
    ///   (a mute stops ticks, not the display);
    /// - else [`DevicePixelRatio::ONE`], for a registry never attached or
    ///   detached.
    ///
    /// A spring whose components are lengths rests within half a device pixel
    /// at this ratio, and re-plans its rest at the first tick that reads a new
    /// one.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        let mut registry = Rc::clone(&self.inner);
        loop {
            let parent = {
                let inner = registry.borrow();
                if inner.closed {
                    return DevicePixelRatio::ONE;
                }
                if let Some(ratio) = &inner.device_pixel_ratio {
                    return ratio.get();
                }
                inner.parent.as_ref().and_then(|seat| seat.owner.upgrade())
            };
            let Some(parent) = parent else {
                return DevicePixelRatio::ONE;
            };
            registry = parent;
        }
    }

    /// How many frames were delivered here.
    pub(crate) fn frame(&self) -> u64 {
        self.inner.borrow().frame
    }

    /// Whether the presentation this registry ticks for is building: the
    /// phase of the nearest registry up the chain that has one. `false` when
    /// none is bound, or while the chain is borrowed by a tick (a build does
    /// not run inside a tick).
    #[must_use]
    pub fn is_building(&self) -> bool {
        let mut registry = Some(Rc::clone(&self.inner));
        while let Some(current) = registry {
            let Ok(inner) = current.try_borrow() else {
                return false;
            };
            if let Some(phase) = &inner.build_phase {
                return phase.is_building();
            }
            registry = inner.parent.as_ref().and_then(|seat| seat.owner.upgrade());
        }
        false
    }

    /// Upward traversal needs no descendant snapshot or frame-path cycle stack:
    /// the owner-local tree admits every edge only after this check.
    fn has_ancestor(&self, other: &AnimationRegistry) -> bool {
        let mut ancestor = Some(self.clone());
        while let Some(current) = ancestor {
            if current.is_same(other) {
                return true;
            }
            ancestor = current
                .inner
                .borrow()
                .parent
                .as_ref()
                .and_then(|parent| parent.owner.upgrade())
                .map(|inner| AnimationRegistry { inner });
            debug_assert!(
                ancestor
                    .as_ref()
                    .is_none_or(|parent| !parent.is_same(&current)),
                "BUG: every admitted registry edge is acyclic"
            );
        }
        false
    }

    /// Whether this registry is muted — its controllers and every nested
    /// registry stop advancing.
    #[must_use]
    pub fn is_muted(&self) -> bool {
        self.inner.borrow().muted
    }

    /// Mute or unmute this registry: while muted it delivers no ticks, to its
    /// own controllers or to a nested registry's.
    ///
    /// **The clock keeps running.** Run anchors are absolute, so an unmuted
    /// controller lands where its presentation clock says it should be — it does not
    /// resume from where it stopped: a muted clock still runs, only the
    /// callback is withheld.
    pub fn set_muted(&self, muted: bool) {
        let changed = {
            let mut inner = self.inner.borrow_mut();
            let changed = inner.muted != muted;
            inner.muted = muted;
            changed
        };
        if !changed {
            return;
        }
        self.invalidate_walks();
        let mut retirement = Retirement::new();
        if !muted {
            self.clear_quiet_chain();
            if self.has_frame_demand(self.inherited_ancestor_tick()) {
                Self::request_frame_from(&self.inner, &mut retirement.scope());
            }
        }
        self.tell_pace(&mut retirement.scope());
        retirement.finish();
    }

    /// The effective tick inherited from live ancestors above `self`, folded
    /// top-down with `hold_after` so unmuting a nested registry sees policy
    /// transitions delivered to its parents while it was muted.
    fn inherited_ancestor_tick(&self) -> Option<FrameTick> {
        let mut ticks = Vec::new();
        let mut current = self
            .inner
            .borrow()
            .parent
            .as_ref()
            .and_then(|parent| parent.owner.upgrade())
            .map(|inner| AnimationRegistry { inner });
        while let Some(ancestor) = current {
            let inner = ancestor.inner.borrow();
            if let Some(tick) = inner.last_tick {
                ticks.push(tick);
            }
            current = inner
                .parent
                .as_ref()
                .and_then(|parent| parent.owner.upgrade())
                .map(|inner| AnimationRegistry { inner });
        }
        ticks.into_iter().rev().reduce(FrameTick::hold_after)
    }

    /// The effective tick at `self`, folding live ancestor ticks above `self`
    /// with `self`'s own `last_tick` so attaching a child sees policy changes
    /// delivered to ancestors while `self` was bypassed by a muted parent.
    fn effective_tick(&self) -> Option<FrameTick> {
        let own = self.inner.borrow().last_tick;
        match (self.inherited_ancestor_tick(), own) {
            (Some(inherited), Some(own)) => Some(inherited.hold_after(own)),
            (Some(inherited), None) => Some(inherited),
            (None, own) => own,
        }
    }

    /// Include one-shot settlement and resumption in wake demand, without
    /// making parked or paused work request continuous frames. Ancestor policy
    /// also reaches children that have not observed it while muted.
    fn has_frame_demand(&self, inherited: Option<FrameTick>) -> bool {
        let inner = self.inner.borrow();
        if inner.muted {
            return false;
        }
        let tick = inherited.map_or(inner.last_tick, |tick| {
            Some(tick.hold_after(inner.last_tick.unwrap_or(tick)))
        });
        // These probes read framework-owned scalar state only. No callback or
        // outgoing ownership is invoked or retired while this borrow is held.
        inner
            .active_slots
            .as_slice()
            .iter()
            .filter_map(|&(slot, key)| inner.controller(slot, key))
            .any(|registered| registered.controller.walk_probe().needs_sample(tick))
            || inner
                .children
                .iter()
                .any(|registered| registered.child.has_frame_demand(tick))
    }

    /// The number of controllers registered **with this registry**, not
    /// counting nested ones (see [`attach_child`](Self::attach_child)).
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.borrow().controllers.len()
    }

    /// Whether no controllers are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.inner.borrow().controllers.is_empty()
    }

    /// Whether at least one registered controller is currently running.
    ///
    /// A presentation's frame driver uses it to decide whether
    /// to request the next frame: it calls this after [`AnimationRegistryDriver::tick_all`]
    /// and, if `true`, schedule a wake so the frame loop keeps going. Once the
    /// last running controller completes, `has_running()` returns `false` and
    /// the driver does NOT re-request, so the window quiesces cleanly — no
    /// infinite redraw after all animations settle.
    ///
    /// A scan that finds nothing running is remembered until something can
    /// start a run here or below: a run's frame request (every run start makes
    /// one), an admission, an attach, an unmute or a tick (which resumes
    /// parked runs). Until then a repeated call reads no controller, so a host
    /// that asks once per input event pays for one scan per frame, not per
    /// event. A scan that finds a run stops at the first one.
    ///
    /// Reads the controller's crate-private `walk_probe().live_running`, not
    /// bare `status().is_directional()`: a controller `dispose()`d mid-run keeps
    /// whatever running status it had (`dispose()` deliberately leaves
    /// `status` untouched), so `live_running` is what tells this apart from
    /// a genuinely live run — otherwise a disposed-but-not-yet-unregistered
    /// controller would hold the frame loop open forever.
    #[must_use]
    pub fn has_running(&self) -> bool {
        let inner = self.inner.borrow();
        // A muted registry advances nothing — not its own controllers, not a
        // nested registry's — so nothing under it can hold the frame loop open.
        if inner.muted || inner.quiet.get() {
            return false;
        }
        // Nested registries hold real controllers: a `TickerMode` (and so every
        // `Hero` child) puts its subtree's animations in one, and a frame-loop
        // gate that only looked at this level would stall them after one frame.
        // Recursive probes invoke no user code and retire no owned values.
        let running = inner
            .active_slots
            .as_slice()
            .iter()
            .filter_map(|&(slot, key)| inner.controller(slot, key))
            .any(|registered| {
                #[cfg(test)]
                inner.running_probes.set(inner.running_probes.get() + 1);
                registered.controller.walk_probe().live_running
            })
            || inner
                .children
                .iter()
                .any(|registered| registered.child.has_running());
        inner.quiet.set(!running);
        running
    }

    /// See [`AnimationRegistryDriver::tick_all`].
    pub(crate) fn tick_all(&self, tick: &FrameTick) {
        let mut retirement = Retirement::new();
        self.tick_all_with_recovery(tick, &mut retirement.scope());
        crate::refusal::finish_reporting(retirement, "registry tick", None);
    }

    /// See [`AnimationRegistryDriver::tick_all_with_recovery`].
    pub(crate) fn tick_all_with_recovery(
        &self,
        tick: &FrameTick,
        retirement: &mut RecoveryScope<'_>,
    ) {
        // A tick can resume a parked run anywhere below the root it reaches.
        self.clear_quiet_chain();
        self.tell_pace_due(retirement);
        retirement.run_with(|retirement| {
            let authority = self.frame_authority();
            self.tick_all_with_retirement(*tick, &authority, None, retirement);
        });
    }

    /// A directly ticked subtree retains the clock authority of its live parent
    /// chain. Single-parent acyclic admission bounds this upward traversal.
    fn frame_authority(&self) -> Weak<RefCell<AnimationRegistryInner>> {
        let mut registry = Rc::clone(&self.inner);
        loop {
            let parent = {
                let inner = registry.borrow();
                inner.parent.as_ref().and_then(|seat| seat.owner.upgrade())
            };
            let Some(parent) = parent else {
                return Rc::downgrade(&registry);
            };
            registry = parent;
        }
    }

    /// No user code runs between a hierarchy mutation and its invalidation.
    /// Walks revalidate their own ancestry, so unrelated healthy peers continue.
    fn invalidate_walks(&self) {
        let root = self
            .frame_authority()
            .upgrade()
            .expect("BUG: synchronous authority lookup retains a live root");
        let mut inner = root.borrow_mut();
        inner.walk_revision = inner.walk_revision.saturating_add(1);
    }

    fn tick_all_with_retirement<'a>(
        &'a self,
        tick: FrameTick,
        authority: &Weak<RefCell<AnimationRegistryInner>>,
        parent: Option<(&'a FrameWalk<'a>, u64)>,
        retirement: &mut RecoveryScope<'_>,
    ) {
        let walk = FrameWalk {
            registry: self,
            parent,
            authority,
            validated_revision: Cell::new(None),
        };
        if !walk.has_live_parent() {
            return;
        }
        let (fence, mut children, previous_active) = {
            let mut inner = self.inner.borrow_mut();
            inner.quiet.set(false);
            if inner
                .frame_authority
                .as_ref()
                .is_some_and(|previous| !Weak::ptr_eq(previous, authority))
            {
                inner.last_tick = None;
                for (_, registered) in &mut inner.controllers {
                    // Published elapsed may precede a failed source's dispatched
                    // tick. Resume the actual sample, as an individual rebind does.
                    registered.anchor = RunAnchor::resume(
                        &registered.controller,
                        registered.controller.last_elapsed(),
                    );
                    registered.last_gen = registered.controller.run_generation();
                    registered.last_tick = None;
                }
            }
            if inner
                .frame_authority
                .as_ref()
                .is_none_or(|previous| !Weak::ptr_eq(previous, authority))
            {
                inner.frame_authority = Some(Weak::clone(authority));
            }
            inner.last_tick = Some(tick.hold_after(inner.last_tick.unwrap_or(tick)));
            inner.frame = inner.frame.saturating_add(1);
            let active_tick = inner
                .last_tick
                .expect("BUG: registry frame stores its tick before walking children");
            let frame = inner.frame;
            let previous_active = inner.active_tick.replace((active_tick, frame));
            let mut children = std::mem::take(&mut inner.child_snapshot);
            children.extend(
                inner
                    .children
                    .iter()
                    .map(|registered| (registered.slot, Terminal::new(registered.child.clone()))),
            );
            (inner.next_id, children, previous_active)
        };
        struct RestoreActiveTick<'a> {
            inner: &'a RefCell<AnimationRegistryInner>,
            previous: Option<(FrameTick, u64)>,
        }
        impl Drop for RestoreActiveTick<'_> {
            fn drop(&mut self) {
                self.inner.borrow_mut().active_tick = self.previous;
            }
        }
        let _active_guard = RestoreActiveTick {
            inner: &self.inner,
            previous: previous_active,
        };

        // Capture this walk's admissions before a tracing subscriber can reenter
        // registration. Only the public entry owns a span; descendants share it.
        let profile = parent
            .is_none()
            .then(crate::observability::ProfileSpan::tick);

        // A muted registry delivers no tick — not to its own controllers, not
        // to a nested registry's. The anchors are absolute and left alone, so
        // the clock keeps running underneath: an unmute lands the animation
        // where its presentation clock says. A new root first establishes its
        // own anchors instead of comparing unrelated absolute clock readings.
        for (slot, child) in children.drain(..) {
            if walk.is_live() {
                let tick = self
                    .inner
                    .borrow()
                    .last_tick
                    .expect("BUG: registry frame stores its tick before walking children");
                retirement.run_with(|retirement| {
                    child.tick_all_with_retirement(
                        tick,
                        authority,
                        Some((&walk, slot)),
                        retirement,
                    );
                });
            }
            // Retire visited and withdrawn entries independently, before the
            // next peer. A failed destructor joins this walk's first failure.
            retirement.retire(child);
        }
        {
            let mut inner = self.inner.borrow_mut();
            // A reentrant walk may have returned another empty allocation.
            // Preserve the larger one; neither buffer owns user captures here.
            if children.capacity() > inner.child_snapshot.capacity() {
                std::mem::swap(&mut children, &mut inner.child_snapshot);
            }
        }

        let mut cursor = 0u64;
        let mut idx = 0usize;
        let mut seen_epoch = u64::MAX;
        loop {
            if !walk.has_live_parent() {
                break;
            }
            let step = {
                let mut inner = self.inner.borrow_mut();
                let tick = inner
                    .last_tick
                    .expect("BUG: registry frame stores its tick before walking controllers");
                let frame = inner.frame;
                // Re-read per iteration, not only captured at entry above: a
                // listener that mutes the registry mid-walk must stop the
                // rest of this frame's entries from ticking.
                if inner.muted {
                    RegistryWalkStep::Finished
                } else {
                    if seen_epoch != inner.active_slots.epoch {
                        idx = inner
                            .active_slots
                            .slots
                            .partition_point(|&(id, _)| id < cursor);
                        seen_epoch = inner.active_slots.epoch;
                    }
                    let mut next_step = RegistryWalkStep::Finished;
                    while let Some(&(id, key)) = inner.active_slots.slots.get(idx) {
                        if id >= fence {
                            break;
                        }
                        cursor = id + 1;
                        let outcome = inner
                            .controller_mut(id, key)
                            .map_or(RegistryWalkStep::Idle, |registered| {
                                registered.step(tick, frame)
                            });
                        match outcome {
                            RegistryWalkStep::Idle => {
                                inner.active_slots.slots.remove(idx);
                                inner.active_slots.epoch = inner.active_slots.epoch.wrapping_add(1);
                                seen_epoch = inner.active_slots.epoch;
                            }
                            RegistryWalkStep::NotRunning => {
                                idx += 1;
                            }
                            candidate => {
                                idx += 1;
                                next_step = candidate;
                                break;
                            }
                        }
                    }
                    next_step
                }
            };

            match step {
                RegistryWalkStep::Finished => break,
                RegistryWalkStep::NotRunning | RegistryWalkStep::Idle => {}
                RegistryWalkStep::Settling(controller, generation, reason) => {
                    let controller = Terminal::new(controller);
                    retirement.run_with(|retirement| {
                        controller.settle_run(generation, reason, retirement);
                    });
                    retirement.retire(controller);
                }
                RegistryWalkStep::Running(controller, elapsed) => {
                    let controller = Terminal::new(controller);
                    retirement.run_with(|retirement| {
                        controller.tick_at_with_retirement(elapsed, retirement);
                    });
                    retirement.retire(controller);
                }
            }
        }
        if let Some(profile) = profile {
            profile.close();
        }
    }
}

/// One step of [`AnimationRegistry::tick_all`]'s cursor walk over `controllers`.
enum RegistryWalkStep {
    /// The walk's range is exhausted, or the registry was muted mid-walk:
    /// either way the walk ends here.
    Finished,
    /// The controller at this position is not running (e.g. parked under
    /// reduced motion); skip it for this frame but keep it in `active_slots`.
    NotRunning,
    /// The controller has no active run and can be removed from `active_slots`.
    Idle,
    /// The controller is running; tick it with the given elapsed duration
    /// once the registry borrow guarding this step is released.
    Running(AnimationController, Duration),
    Settling(AnimationController, u64, crate::controller::SettleReason),
}

impl std::fmt::Debug for AnimationRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationRegistry")
            .field("registered", &self.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod retirement_tests;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Animation;

    #[test]
    fn saturated_walk_revisions_revalidate_ancestor_admission() {
        for revision in [u64::MAX - 1, u64::MAX] {
            for mute in [false, true] {
                let root = AnimationRegistry::new();
                let middle = AnimationRegistry::new();
                let leaf = AnimationRegistry::new();
                let seat = root.attach_child(&middle).expect("middle admission");
                middle.attach_child(&leaf).expect("leaf admission");
                let trigger =
                    AnimationController::builder(Duration::from_millis(50)).build_on(Some(&leaf));
                let resident =
                    AnimationController::builder(Duration::from_millis(200)).build_on(Some(&leaf));
                trigger.controller().forward().expect("trigger starts");
                let run = resident.controller().forward().expect("resident starts");
                // Only a private seed can reach the saturation boundary.
                root.inner.borrow_mut().walk_revision = revision;
                let mut clock = crate::MotionClock::new();
                root.tick_all(&clock.frame(Duration::ZERO));
                let changing_root = root.clone();
                let _subscription = trigger.controller().listen_status(Rc::new(move |_| {
                    if mute {
                        changing_root.set_muted(true);
                    } else {
                        changing_root.detach_child(&seat);
                    }
                }));
                root.tick_all(&clock.frame(Duration::from_millis(100)));
                assert_eq!(
                    resident.controller().value(),
                    0.0,
                    "saturation cannot preserve stale admission: revision={revision}, mute={mute}"
                );
                assert!(run.is_pending());
                if mute {
                    root.set_muted(false);
                } else {
                    root.attach_child(&middle).expect("fresh admission");
                }
                root.tick_all(&clock.frame(Duration::from_millis(200)));
                assert!(
                    run.is_complete(),
                    "a recovered admission remains deliverable"
                );
            }
        }
    }

    #[test]
    fn registration_exhaustion_preserves_admitted_work() {
        for (remaining, child_last) in [(1, false), (1, true), (2, false), (2, true)] {
            let registry = AnimationRegistry::new();
            // Seed the private counter boundary, then use the production admission
            // seam and public owning-handle refusal and retirement.
            registry.inner.borrow_mut().next_id = u64::MAX - remaining;
            let preceding = AnimationController::builder(Duration::from_secs(1)).build();
            let preceding_child = AnimationRegistry::new();
            let preceding_id = if remaining == 2 {
                let id = if child_last {
                    registry
                        .try_register_resuming(&preceding, Duration::ZERO)
                        .expect("private token admission")
                } else {
                    preceding_child
                        .try_register_resuming(&preceding, Duration::ZERO)
                        .expect("private token admission");
                    registry
                        .attach_child(&preceding_child)
                        .expect("penultimate child identity admitted")
                };
                preceding
                    .forward()
                    .expect("penultimate admitted run starts");
                Some(id)
            } else {
                None
            };
            let child = AnimationRegistry::new();
            let animation = AnimationController::builder(Duration::from_secs(1)).build();
            let last = if child_last {
                child
                    .try_register_resuming(&animation, Duration::ZERO)
                    .expect("private token admission");
                registry
                    .attach_child(&child)
                    .expect("last child identity admitted")
            } else {
                registry
                    .try_register_resuming(&animation, Duration::ZERO)
                    .expect("last controller identity admitted")
            };
            animation.forward().expect("last admitted run starts");
            let refused = AnimationController::builder(Duration::from_secs(1)).build();
            for handle in [&registry, &registry.clone()] {
                assert_eq!(
                    handle.try_register_resuming(&refused, Duration::ZERO),
                    Err(AnimationRegistrationError::Exhausted)
                );
                assert_eq!(
                    handle.attach_child(&AnimationRegistry::new()),
                    Err(AnimationRegistrationError::Exhausted)
                );
            }
            registry.tick_all(
                &crate::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.0)),
            );
            registry.tick_all(
                &crate::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.5)),
            );
            assert_eq!(
                animation.value(),
                0.5,
                "final slot remains in the exclusive fence"
            );
            if preceding_id.is_some() {
                assert_eq!(
                    preceding.value(),
                    0.5,
                    "mixed preceding admission remains deliverable"
                );
            }
            registry.tick_all(
                &crate::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.0)),
            );
            assert_eq!(
                animation.value(),
                1.0,
                "last admitted run makes progress after refusal"
            );
            assert!(!registry.has_running());
            if let Some(preceding_id) = preceding_id {
                assert_eq!(preceding.value(), 1.0, "both mixed admissions complete");
                registry.unregister(&preceding_id);
                registry.detach_child(&preceding_id);
            }
            registry.unregister(&last);
            registry.detach_child(&last);
            assert_eq!(
                registry.try_register_resuming(&refused, Duration::ZERO),
                Err(AnimationRegistrationError::Exhausted)
            );
            assert!(
                registry.attach_child(&child) == Err(AnimationRegistrationError::Exhausted),
                "removal cannot reset exhaustion"
            );

            struct RejectedCapture(Rc<Cell<usize>>);
            impl Drop for RejectedCapture {
                fn drop(&mut self) {
                    self.0.set(self.0.get() + 1);
                    panic!("rejected controller capture");
                }
            }
            let drops = Rc::new(Cell::new(0));
            let mut rejected = AnimationController::builder(Duration::from_secs(1)).build_on(None);
            let probe = RejectedCapture(Rc::clone(&drops));
            rejected
                .controller()
                .listen_status(Rc::new(move |_| {
                    let _capture = &probe;
                }))
                .forget();
            assert_eq!(
                rejected.rebind(Some(&registry)),
                Err(AnimationRegistrationError::Exhausted)
            );
            assert!(!rejected.is_bound());
            assert_eq!(
                drops.get(),
                0,
                "refusal preserves the owning handle's captures"
            );
            let failure = flui_foundation::panic::catch(|| rejected.dispose())
                .expect_err("explicit owner retirement fails");
            assert_eq!(failure.text(), Some("rejected controller capture"));
            drop(failure);
            assert_eq!(drops.get(), 1);
            rejected.dispose();
            assert_eq!(
                registry.try_register_resuming(&refused, Duration::ZERO),
                Err(AnimationRegistrationError::Exhausted)
            );
            let fresh = AnimationRegistry::new();
            let fresh_id = fresh
                .try_register_resuming(&refused, Duration::ZERO)
                .expect("independent registry still admits");
            refused.forward().expect("fresh run");
            fresh.tick_all(
                &crate::MotionClock::new().frame(std::time::Duration::from_secs_f64(0.0)),
            );
            fresh.tick_all(
                &crate::MotionClock::new().frame(std::time::Duration::from_secs_f64(1.0)),
            );
            assert_eq!(
                refused.value(),
                1.0,
                "fresh registry advances after contained failure"
            );
            fresh.unregister(&fresh_id);
        }
    }

    #[test]
    fn rebind_refused_by_an_exhausted_registry_settles_unbound() {
        for fails in [false, true] {
            let old = AnimationRegistry::new();
            let exhausted = AnimationRegistry::new();
            let healthy = AnimationRegistry::new();
            exhausted.inner.borrow_mut().next_id = u64::MAX;
            let motion = crate::MotionSpec::Curve {
                duration: Duration::from_secs(1),
                curve: crate::SharedCurve::new(crate::curves::LINEAR),
            };
            let mut refused =
                crate::AnimatedValue::try_new(0.0, motion.clone(), Some(&old)).unwrap();
            let mut accepted = crate::AnimatedValue::try_new(0.0, motion, Some(&old)).unwrap();
            let refused_run = refused.animate_to(1.0).unwrap();
            let accepted_run = accepted.animate_to(2.0).unwrap();
            refused_run.when_complete_or_cancel({
                let old = old.clone();
                let healthy = healthy.clone();
                move |result| {
                    assert!(result.is_ok());
                    assert!(old.is_empty());
                    assert_eq!(
                        healthy.len(),
                        1,
                        "accepted tail binds before refusal delivery"
                    );
                    assert!(!fails, "refused migration delivery failure");
                }
            });
            let result = flui_foundation::panic::catch(|| {
                crate::AnimationRegistryUpdate::run(|update| {
                    update.rebind(&mut refused, Some(&exhausted));
                    update.rebind(&mut accepted, Some(&healthy));
                })
            });
            if fails {
                assert_eq!(
                    result.unwrap_err().text(),
                    Some("refused migration delivery failure")
                );
            } else {
                assert_eq!(result.unwrap(), Err(AnimationRegistrationError::Exhausted));
            }
            assert!(old.is_empty() && exhausted.is_empty());
            assert_eq!(refused.value(), 1.0);
            assert!(refused_run.is_complete() && accepted_run.is_pending());
            let mut clock = crate::MotionClock::new();
            healthy.tick_all(&clock.frame(Duration::ZERO));
            healthy.tick_all(&clock.frame(Duration::from_secs(1)));
            assert_eq!(accepted.value(), 2.0);
            assert!(accepted_run.is_complete());
            drop((refused, accepted));
            assert!(healthy.is_empty());
        }
        for repeat in [false, true] {
            let old = AnimationRegistry::new();
            let exhausted = AnimationRegistry::new();
            exhausted.inner.borrow_mut().next_id = u64::MAX;
            let mut owner =
                AnimationController::builder(Duration::from_secs(1)).build_on(Some(&old));
            let observer = owner.controller().clone();
            let run = if repeat {
                observer.repeat(crate::RepeatMode::Restart)
            } else {
                observer.forward()
            }
            .expect("admitted run");
            let mut clock = crate::MotionClock::new();
            old.tick_all(&clock.frame(Duration::ZERO));
            old.tick_all(&clock.frame(Duration::from_millis(400)));
            assert_eq!(observer.value(), 0.4);
            assert_eq!(
                owner.rebind(Some(&exhausted)),
                Err(AnimationRegistrationError::Exhausted)
            );
            assert!(old.is_empty(), "refusal withdraws the preceding seat");
            assert!(exhausted.is_empty());
            assert!(!owner.is_bound());
            assert_eq!(
                owner.rebind(Some(&exhausted)),
                Err(AnimationRegistrationError::Exhausted)
            );
            if repeat {
                assert_eq!(observer.value(), 0.0);
                assert!(run.is_pending(), "an infinite repeat parks on refusal");
                owner
                    .rebind(Some(&old))
                    .expect("independent registry still admits");
                old.tick_all(&clock.frame(Duration::from_secs(1)));
                old.tick_all(&clock.frame(Duration::from_millis(1200)));
                assert_eq!(observer.value(), 0.2);
                drop(owner);
                assert!(run.is_canceled());
            } else {
                assert_eq!(observer.value(), 1.0);
                assert!(run.is_complete(), "a finite run lands without a clock");
                assert!(!observer.is_animating());
            }
        }
    }

    #[test]
    fn a_terminal_frame_counter_still_delivers_fresh_runs() {
        use crate::{Animation, MotionClock, MotionSpec, SharedCurve, curves};
        let registry = AnimationRegistry::new();
        registry.inner.borrow_mut().frame = u64::MAX - 2;
        let mut clock = MotionClock::new();
        let owner = AnimationController::builder(Duration::from_secs(1)).build_on(Some(&registry));
        let controller = owner.controller();
        let _old = controller.forward().expect("initial run");
        registry.tick_all(&clock.frame(Duration::ZERO));
        registry.tick_all(&clock.frame(Duration::from_millis(100)));
        for millis in [200, 400] {
            let seam = controller.value();
            let _next = controller
                .retarget(
                    0.8,
                    &MotionSpec::Curve {
                        duration: Duration::from_secs(1),
                        curve: SharedCurve::new(curves::LINEAR),
                    },
                )
                .expect("terminal counter retains run admission");
            registry.tick_all(&clock.frame(Duration::from_millis(millis)));
            assert_eq!(
                controller.value(),
                seam,
                "exhausted frame stamps cannot qualify a continuation"
            );
            registry.tick_all(&clock.frame(Duration::from_millis(millis + 100)));
            assert!(
                controller.value() > seam,
                "subsequent frames still advance the admitted run"
            );
        }
    }

    /// An idle registry is scanned once; repeated queries between frames read
    /// no controller, and every way a run can start is still observed.
    #[test]
    fn an_idle_registry_is_scanned_once_between_run_starts() {
        use crate::MotionClock;
        let root = AnimationRegistry::new();
        let child = AnimationRegistry::new();
        let _seat = root.attach_child(&child).expect("child admission");
        let idle: [_; 3] = std::array::from_fn(|_| {
            AnimationController::builder(Duration::from_secs(1)).build_on(Some(&root))
        });
        let nested = AnimationController::builder(Duration::from_secs(1)).build_on(Some(&child));
        let probes = || root.inner.borrow().running_probes.get();

        assert!(!root.has_running());
        let first_scan = probes();
        assert_eq!(
            first_scan, 0,
            "idle controllers are not in active_slots, so the first query probes none"
        );
        for _ in 0..10 {
            assert!(!root.has_running());
        }
        assert_eq!(probes(), first_scan, "an idle registry is not rescanned");
        let _keep_idle = &idle;

        let _run = nested.controller().forward().expect("nested run admission");
        assert!(
            root.has_running(),
            "a run started below the root is observed"
        );

        let mut clock = MotionClock::new();
        root.tick_all(&clock.frame(Duration::ZERO));
        root.tick_all(&clock.frame(Duration::from_secs(2)));
        assert!(!root.has_running(), "a completed run releases the root");
        let settled = probes();
        assert!(!root.has_running());
        assert_eq!(probes(), settled, "the settled registry is not rescanned");
    }

    #[test]
    fn active_slots_skip_idle_controllers_and_keep_parked_runs_resumable() {
        use crate::MotionClock;

        let animation_registry = AnimationRegistry::new();
        let _idle: Vec<_> = (0..64)
            .map(|_| {
                AnimationController::builder(Duration::from_secs(1))
                    .build_on(Some(&animation_registry))
            })
            .collect();
        let active = AnimationController::builder(Duration::from_millis(100))
            .build_on(Some(&animation_registry));

        assert!(!animation_registry.has_running());
        assert_eq!(animation_registry.inner.borrow().running_probes.get(), 0);
        assert!(animation_registry.inner.borrow().active_slots.is_empty());

        let run = active.controller().forward().expect("active run starts");
        assert!(animation_registry.has_running());
        assert_eq!(animation_registry.inner.borrow().active_slots.len(), 1);
        assert_eq!(
            animation_registry.inner.borrow().running_probes.get(),
            1,
            "only the active controller is probed, not the 64 idle ones"
        );

        let mut clock = MotionClock::new();
        animation_registry.tick_all(&clock.frame(Duration::ZERO));
        animation_registry.tick_all(&clock.frame(Duration::from_millis(150)));
        assert!(run.is_complete());
        assert!(!animation_registry.has_running());
        // Next tick prunes the completed controller from active_slots.
        animation_registry.tick_all(&clock.frame(Duration::from_millis(16)));
        assert!(animation_registry.inner.borrow().active_slots.is_empty());

        // Reduced motion: a parked run stays in active_slots and resumes when policy returns to Full.
        let mut clock = MotionClock::new();
        clock.set_system_motion(flui_platform::MotionPreference::Reduce);
        animation_registry.tick_all(&clock.frame(Duration::ZERO));
        let _repeat = active
            .controller()
            .repeat(crate::RepeatMode::Restart)
            .expect("repeat parks under reduced motion");
        assert!(!animation_registry.inner.borrow().active_slots.is_empty());
        clock.set_system_motion(flui_platform::MotionPreference::NoPreference);
        animation_registry.tick_all(&clock.frame(Duration::from_millis(16)));
        assert!(
            animation_registry.has_running(),
            "parked repeat resumed on Full policy"
        );
    }
}
