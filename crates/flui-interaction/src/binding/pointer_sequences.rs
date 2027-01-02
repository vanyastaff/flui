//! Admitted contacts: the route each Down resolved, its capture and path,
//! and the refusals and teardown barriers around them.

use flui_foundation::ShortSort as _;
use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use flui_foundation::InputSequenceId;
use flui_platform::EventTime;
use smallvec::SmallVec;

use super::tap_contact::{OwedTap, TapContact, TapEnd};
use crate::{
    events::{DeviceId, PointerEvent, PointerMove, PointerSource},
    ids::{InputSurface, PointerId},
    pointer::{ContactPath, ResolvedRouteToken, pointer_capture::ContactCapture},
};

/// Upper bound on simultaneously-tracked pointers.
///
/// Per-pointer state (hit tests, paths, arena entries, recogniser maps)
/// grows with active pointers; an untrusted event source could open unbounded
/// pointers to exhaust memory. Real hardware tops out around 10–16 touches, so
/// a Down at the cap means an earlier contact lost its terminal (a backend
/// that never reuses pointer ids leaves one behind per lost Up): the oldest
/// contact is cancelled to admit it.
pub(super) const MAX_SIMULTANEOUS_POINTERS: usize = 32;

/// Contact admission identity, independent of a reusable platform pointer ID:
/// the [`InputSequenceId`] the binding minted at Down (ADR-0207 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PointerSequence(pub(super) InputSequenceId);

/// Per-pointer state cached at Down. The owner-local resolved token retains
/// the admitted handlers and transforms that Move reuses and Up/Cancel releases.
/// The original spatial hit snapshot is no longer needed after resolution.
///
/// `token` is `None` when no interaction lane was active at Down (a
/// gesture-only binding without a mounted tree) or when the path carried no
/// pointer targets; the pointer router still routes such events.
#[derive(Clone)]
pub(super) struct CachedPointerRoute {
    pub(super) token: Option<ResolvedRouteToken>,
    pub(super) sequence: PointerSequence,
    /// The surface that admitted the Down. The contact's tail stays with it
    /// wherever the platform reports it (capture, ADR-0207 §5).
    pub(super) surface: InputSurface,
    pub(super) capture: Rc<ContactCapture>,
    /// Where the finger is at a frame; `None` for a contact that follows its readings.
    pub(super) path: Option<Box<ContactPath>>,
    /// Latest admitted source metadata, so lifecycle cancellation preserves
    /// the tool and role most recently observed on this contact.
    pub(super) pointer: PointerSource,
    /// Last accepted measured contact timestamp, retained for lifecycle
    /// cancellation that has no new platform timestamp of its own.
    pub(super) time: EventTime,
    /// The press the host named this contact by, for a platform that asks about it.
    pub(super) press: Option<flui_foundation::PressId>,
    /// The contact's tap record, `None` when no live region heard its down (ADR-0424 §3).
    pub(super) tap: Option<Rc<TapContact>>,
}

/// A route [`PointerSequences`] removed: by [`detach`](PointerSequences::detach),
/// [`drain`](PointerSequences::drain) or an [`admit`](PointerSequences::admit) that replaced
/// it. The route is reached only through [`end`](Self::end), which commits how the contact
/// ended on its tap record before any callback runs (ADR-0424 §3).
#[must_use = "a removed route is reached only through `RemovedRoute::end`"]
pub(super) struct RemovedRoute {
    route: CachedPointerRoute,
}

impl RemovedRoute {
    /// Commits `end` on the contact's tap record and answers the route with what the
    /// caller owes the regions: the terminal, or nothing when no region heard the contact,
    /// the record had already ended, or a delivery of its `Down` on the stack owes it.
    #[must_use]
    pub(super) fn end(self, end: TapEnd) -> (CachedPointerRoute, Option<OwedTap>) {
        let owed = self.route.tap.as_ref().and_then(|tap| tap.end(end));
        (self.route, owed)
    }
}

/// What lifecycle cancellation needs of a contact, copied out of the map
/// before any callback runs.
#[derive(Clone, Copy)]
pub(super) struct ContactSnapshot {
    pub(super) pointer: PointerSource,
    pub(super) surface: InputSurface,
    pub(super) time: EventTime,
    pub(super) sequence: PointerSequence,
}

/// A contact whose capture was released, with whether a delivery round still
/// owns a committed prefix of it.
pub(super) struct ReleaseRequest {
    pub(super) contact: ContactSnapshot,
    pub(super) delivering: bool,
}

/// A contact whose route owes `Cancel(Claimed)` to every target but its owner.
pub(super) struct ClaimDebt {
    pub(super) contact: ContactSnapshot,
    pub(super) token: Option<ResolvedRouteToken>,
    pub(super) capture: Rc<ContactCapture>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefusalPolicy {
    NativeTerminal,
    FreshDown(Option<DeviceId>),
}

#[derive(Clone, Copy)]
struct RefusedContact {
    pointer: PointerId,
    policy: RefusalPolicy,
}

#[derive(Default)]
enum RefusedContacts {
    #[default]
    Empty,
    Tracking(Box<[Option<RefusedContact>; MAX_SIMULTANEOUS_POINTERS]>),
    Saturated,
}

impl RefusedContacts {
    fn contains(&self, pointer: PointerId, device: Option<DeviceId>) -> bool {
        match self {
            Self::Empty => false,
            Self::Tracking(ids) => ids.iter().flatten().any(|entry| {
                entry.pointer == pointer
                    && match entry.policy {
                        RefusalPolicy::NativeTerminal => true,
                        RefusalPolicy::FreshDown(released_device) => released_device == device,
                    }
            }),
            Self::Saturated => true,
        }
    }

    fn insert(&mut self, pointer: PointerId, policy: RefusalPolicy) {
        if matches!(self, Self::Empty) {
            let mut slots = Box::new([None; MAX_SIMULTANEOUS_POINTERS]);
            slots[0] = Some(RefusedContact { pointer, policy });
            *self = Self::Tracking(slots);
            return;
        }
        if let Self::Tracking(ids) = self {
            if ids.iter().flatten().any(|entry| entry.pointer == pointer) {
                return;
            }
            if let Some(slot) = ids.iter_mut().find(|slot| slot.is_none()) {
                *slot = Some(RefusedContact { pointer, policy });
            } else {
                *self = Self::Saturated;
            }
        }
    }

    fn finish(&mut self, pointer: PointerId) {
        if let Self::Tracking(ids) = self
            && let Some(slot) = ids
                .iter_mut()
                .find(|slot| slot.is_some_and(|entry| entry.pointer == pointer))
        {
            *slot = None;
        }
    }
}

/// Re-entrancy barrier for abnormal pointer-sequence teardown.
pub(super) struct PointerTeardownGuard<'a> {
    active: &'a RefCell<FxHashSet<PointerId>>,
    pointer: PointerId,
}

impl Drop for PointerTeardownGuard<'_> {
    fn drop(&mut self) {
        self.active.borrow_mut().remove(&self.pointer);
    }
}

pub(super) struct AllPointerTeardownGuard<'a> {
    active: &'a Cell<bool>,
}

impl Drop for AllPointerTeardownGuard<'_> {
    fn drop(&mut self) {
        self.active.set(false);
    }
}

/// Admitted contact sequences of one binding.
///
/// A contact is one physical pointer, so it is keyed by its [`PointerId`] and
/// records the [`InputSurface`] that admitted it: a Down on another surface
/// supersedes it, and its Move/Up/Cancel are delivered on the admitting
/// surface's route wherever they are reported. A refused Down admits no route;
/// its tail stays refused until that contact terminates. Refusals occupy a
/// fixed array bounded by the admission limit; once it fills, every untracked
/// Move/Up/Cancel is suppressed until a lifecycle reset, so a hostile stream
/// of distinct refused identities cannot grow owner state.
#[derive(Default)]
pub(super) struct PointerSequences {
    routes: RefCell<FxHashMap<PointerId, CachedPointerRoute>>,
    refused: RefCell<RefusedContacts>,
    /// Prevent route/member destructors from starting a replacement pointer
    /// transaction while abnormal teardown is still draining its snapshot.
    retiring: RefCell<FxHashSet<PointerId>>,
    retiring_all: Cell<bool>,
}

impl PointerSequences {
    pub(super) fn len(&self) -> usize {
        self.routes.borrow().len()
    }

    pub(super) fn contains(&self, pointer: PointerId) -> bool {
        self.routes.borrow().contains_key(&pointer)
    }

    /// The sequence the contact admitted as `pointer` belongs to, and the
    /// surface that admitted its Down.
    pub(super) fn admission_of(
        &self,
        pointer: PointerId,
    ) -> Option<(InputSequenceId, InputSurface)> {
        self.routes
            .borrow()
            .get(&pointer)
            .map(|route| (route.sequence.0, route.surface))
    }

    pub(super) fn is_current(&self, pointer: PointerId, sequence: PointerSequence) -> bool {
        self.routes
            .borrow()
            .get(&pointer)
            .is_some_and(|cached| cached.sequence == sequence)
    }

    #[expect(
        clippy::option_option,
        reason = "outer: whether the pointer has a contact; inner: whether its Down resolved a lane route"
    )]
    pub(super) fn token(&self, pointer: PointerId) -> Option<Option<ResolvedRouteToken>> {
        self.routes
            .borrow()
            .get(&pointer)
            .map(|cached| cached.token.clone())
    }

    /// The capture of the contact `token` was resolved for.
    pub(super) fn capture_for(
        &self,
        pointer: PointerId,
        token: Option<&ResolvedRouteToken>,
    ) -> Option<Rc<ContactCapture>> {
        self.routes
            .borrow()
            .get(&pointer)
            .filter(|cached| cached.token.as_ref() == token)
            .map(|cached| Rc::clone(&cached.capture))
    }

    pub(super) fn capture_of(
        &self,
        pointer: PointerId,
        sequence: PointerSequence,
    ) -> Option<Rc<ContactCapture>> {
        self.routes
            .borrow()
            .get(&pointer)
            .filter(|cached| cached.sequence == sequence)
            .map(|cached| Rc::clone(&cached.capture))
    }

    /// The live contact of the press a host named `press`.
    pub(super) fn contact_of_press(&self, press: flui_foundation::PressId) -> Option<PointerId> {
        let retiring = self.retiring.borrow();
        self.routes
            .borrow()
            .values()
            .find(|cached| cached.press == Some(press))
            .map(|cached| cached.pointer.id)
            .filter(|pointer| !retiring.contains(pointer))
    }

    pub(super) fn release_requested(&self, pointer: PointerId) -> bool {
        self.routes
            .borrow()
            .get(&pointer)
            .is_some_and(|cached| cached.capture.release_requested())
    }

    /// Whether [`Self::release_requests`] would answer any contact, at the cost of
    /// no list: a frame asks several times, and nearly always for nothing.
    pub(super) fn has_release_request(&self) -> bool {
        let retiring = self.retiring.borrow();
        self.routes.borrow().values().any(|cached| {
            cached.capture.release_requested() && !retiring.contains(&cached.pointer.id)
        })
    }

    /// Contacts whose capture was released, excluding those already retiring.
    pub(super) fn release_requests(&self) -> SmallVec<[ReleaseRequest; 4]> {
        let routes = self.routes.borrow();
        let retiring = self.retiring.borrow();
        routes
            .values()
            .filter(|cached| {
                cached.capture.release_requested() && !retiring.contains(&cached.pointer.id)
            })
            .map(|cached| ReleaseRequest {
                contact: Self::snapshot(cached),
                delivering: cached.capture.is_delivering(),
            })
            .collect()
    }

    /// Every contact, or only those on hardware `device`, in pointer order.
    pub(super) fn contacts(&self, device: Option<DeviceId>) -> Vec<ContactSnapshot> {
        let mut contacts: Vec<_> = self
            .routes
            .borrow()
            .values()
            .filter(|cached| device.is_none_or(|device| cached.pointer.device == Some(device)))
            .map(Self::snapshot)
            .collect();
        contacts.sort_short_by_key(|contact| contact.pointer.id);
        contacts
    }

    /// The contact admitted first, excluding those already retiring.
    pub(super) fn oldest(&self) -> Option<ContactSnapshot> {
        let retiring = self.retiring.borrow();
        self.routes
            .borrow()
            .values()
            .filter(|cached| !retiring.contains(&cached.pointer.id))
            .min_by_key(|cached| cached.sequence.0)
            .map(Self::snapshot)
    }

    /// Whether [`Self::claim_debts`] would answer any contact, at the cost of no
    /// list.
    pub(super) fn has_claim_debt(&self) -> bool {
        let retiring = self.retiring.borrow();
        self.routes
            .borrow()
            .values()
            .any(|cached| cached.capture.owes_claim() && !retiring.contains(&cached.pointer.id))
    }

    /// Contacts an arena hand-off left owing `Cancel(Claimed)` to the rest of
    /// their route, in pointer order, excluding those already retiring.
    pub(super) fn claim_debts(&self) -> SmallVec<[ClaimDebt; 2]> {
        let routes = self.routes.borrow();
        let retiring = self.retiring.borrow();
        let mut debts: SmallVec<[ClaimDebt; 2]> = routes
            .values()
            .filter(|cached| cached.capture.owes_claim() && !retiring.contains(&cached.pointer.id))
            .map(|cached| ClaimDebt {
                contact: Self::snapshot(cached),
                token: cached.token.clone(),
                capture: Rc::clone(&cached.capture),
            })
            .collect();
        debts.sort_short_by_key(|debt| debt.contact.pointer.id);
        debts
    }

    fn snapshot(cached: &CachedPointerRoute) -> ContactSnapshot {
        ContactSnapshot {
            pointer: cached.pointer,
            surface: cached.surface,
            time: cached.time,
            sequence: cached.sequence,
        }
    }

    /// Whether a contact's route was last told another position than the finger's
    /// measured one, so that a later frame owes it the difference.
    pub(super) fn has_unsettled_path(&self) -> bool {
        self.routes
            .borrow()
            .values()
            .any(|cached| cached.path.as_ref().is_some_and(|path| path.is_unsettled()))
    }

    /// The contacts whose route was last told another position than the finger's measured
    /// one, in pointer order. Each is asked for its move as its turn comes ([`Self::repeat_at`]),
    /// since the callbacks of the one before can move or end it.
    pub(super) fn unsettled(&self) -> SmallVec<[(PointerId, PointerSequence, InputSurface); 2]> {
        let retiring = self.retiring.borrow();
        let mut unsettled: SmallVec<[_; 2]> = self
            .routes
            .borrow()
            .iter()
            .filter(|(pointer, cached)| {
                !retiring.contains(pointer)
                    && cached.path.as_ref().is_some_and(|path| path.is_unsettled())
            })
            .map(|(&pointer, cached)| (pointer, cached.sequence, cached.surface))
            .collect();
        unsettled.sort_short_by_key(|contact| contact.0);
        unsettled
    }

    /// The move a frame at `frame` owes a contact that measured nothing since the last one:
    /// its latest reading at the position of the frame.
    pub(super) fn repeat_at(&self, pointer: PointerId, frame: EventTime) -> Option<PointerEvent> {
        let routes = self.routes.borrow();
        let movement = routes.get(&pointer)?.path.as_ref()?.repeat_at(frame)?;
        Some(PointerEvent::Move(movement))
    }

    /// The contact's route hears `event` now.
    pub(super) fn told(&self, pointer: PointerId, event: &PointerEvent) {
        if let PointerEvent::Move(movement) = event
            && let Some(cached) = self.routes.borrow_mut().get_mut(&pointer)
            && let Some(path) = cached.path.as_mut()
        {
            path.told(movement);
        }
    }

    /// Put `event`, a move the contact's route is about to hear, where the finger is for a
    /// frame at `frame`. A contact that follows its readings leaves it as it is.
    pub(super) fn aim(&self, pointer: PointerId, event: &mut PointerEvent, frame: EventTime) {
        if let PointerEvent::Move(movement) = event
            && let Some(cached) = self.routes.borrow().get(&pointer)
            && let Some(path) = cached.path.as_ref()
        {
            path.aim(movement, frame);
        }
    }

    /// Record the latest source metadata and timestamp of an admitted contact.
    /// Refuses (returns `false`) a packet from another device: the map key
    /// already matches `PointerId`, and device identity completes the source,
    /// while kind/tool and primary role may change during contact.
    pub(super) fn observe(&self, pointer: &PointerSource, time: Option<EventTime>) -> bool {
        let mut routes = self.routes.borrow_mut();
        let Some(cached) = routes.get_mut(&pointer.id) else {
            return true;
        };
        if cached.pointer.device != pointer.device {
            return false;
        }
        cached.pointer = *pointer;
        if let Some(time) = time {
            cached.time = time;
        }
        true
    }

    /// Note a measured Move on its contact, returning what queues it.
    pub(super) fn advance(
        &self,
        pointer: PointerId,
        movement: &PointerMove,
    ) -> Option<(PointerSequence, InputSurface)> {
        self.routes.borrow_mut().get_mut(&pointer).map(|cached| {
            cached.time = movement.current().time;
            if let Some(path) = cached.path.as_mut() {
                path.record(movement);
            }
            (cached.sequence, cached.surface)
        })
    }

    pub(super) fn route_of(
        &self,
        pointer: PointerId,
    ) -> Option<(PointerSequence, InputSurface, Option<ResolvedRouteToken>)> {
        self.routes
            .borrow()
            .get(&pointer)
            .map(|cached| (cached.sequence, cached.surface, cached.token.clone()))
    }

    /// Admit `route` for `pointer`, answering the route the pointer already had: a contact a
    /// callback earlier in this down's arm admitted for the same pointer.
    #[must_use]
    pub(super) fn admit(
        &self,
        pointer: PointerId,
        route: CachedPointerRoute,
    ) -> Option<RemovedRoute> {
        let replaced = self.routes.borrow_mut().insert(pointer, route);
        replaced.map(|route| RemovedRoute { route })
    }

    /// Remove a contact, ending its capture before any callback can observe it.
    #[must_use]
    pub(super) fn detach(&self, pointer: PointerId) -> Option<RemovedRoute> {
        let cached = self.routes.borrow_mut().remove(&pointer);
        if let Some(cached) = cached.as_ref() {
            cached.capture.end();
        }
        cached.map(|route| RemovedRoute { route })
    }

    /// Yield every admitted contact, in pointer order, and forget refusals.
    /// The maps are empty before the caller runs any callback or destructor.
    #[must_use]
    pub(super) fn drain(&self) -> Vec<(PointerId, RemovedRoute)> {
        self.refused.take();
        let mut routes: Vec<_> = self
            .routes
            .take()
            .into_iter()
            .map(|(pointer, route)| (pointer, RemovedRoute { route }))
            .collect();
        routes.sort_short_by_key(|(pointer, _)| *pointer);
        routes
    }

    /// The tap record of `pointer`'s contact, for the slop latch of an admitted sample.
    pub(super) fn tap_of(&self, pointer: PointerId) -> Option<Rc<TapContact>> {
        self.routes
            .borrow()
            .get(&pointer)
            .and_then(|route| route.tap.clone())
    }

    pub(super) fn refuses_tail(&self, pointer: PointerId, device: Option<DeviceId>) -> bool {
        !self.contains(pointer) && self.refused.borrow().contains(pointer, device)
    }

    pub(super) fn finish_refusal(&self, pointer: PointerId) {
        self.refused.borrow_mut().finish(pointer);
    }

    /// A Down the binding could not admit: its native tail stays refused.
    pub(super) fn refuse(&self, pointer: PointerId) {
        self.refused
            .borrow_mut()
            .insert(pointer, RefusalPolicy::NativeTerminal);
    }

    /// A released capture: the rest of this contact is refused until a fresh
    /// Down from the same device.
    pub(super) fn refuse_released(&self, pointer: PointerSource) {
        self.refused
            .borrow_mut()
            .insert(pointer.id, RefusalPolicy::FreshDown(pointer.device));
    }

    pub(super) fn reset_refusals(&self) {
        self.refused.take();
    }

    pub(super) fn try_retire(&self, pointer: PointerId) -> Option<PointerTeardownGuard<'_>> {
        self.retiring
            .borrow_mut()
            .insert(pointer)
            .then(|| PointerTeardownGuard {
                active: &self.retiring,
                pointer,
            })
    }

    pub(super) fn try_retire_all(&self) -> Option<AllPointerTeardownGuard<'_>> {
        (!self.retiring_all.replace(true)).then(|| AllPointerTeardownGuard {
            active: &self.retiring_all,
        })
    }

    pub(super) fn is_retiring_all(&self) -> bool {
        self.retiring_all.get()
    }

    pub(super) fn is_retiring(&self, pointer: PointerId) -> bool {
        self.retiring.borrow().contains(&pointer)
    }

    pub(super) fn is_retiring_any(&self) -> bool {
        self.retiring_all.get() || !self.retiring.borrow().is_empty()
    }
}
