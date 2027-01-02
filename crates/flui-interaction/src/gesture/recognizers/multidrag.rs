//! Independent owner-local drags, one client per accepted contact.
use super::{
    callback_containment::{
        finish_containment, invoke_callback, retire_callback, retire_callbacks, withdraw_cancelled,
    },
    contact::{ArenaMembership, ContactId},
    recognizer::{
        CancelOutcome, EventTimeline, GestureRecognizer, event_time, motion_history,
        position_in_frame,
    },
};
use crate::containment::keep_first;
use crate::gesture::observer::GestureContest;
use crate::{
    containment::{FirstPanic, catch, caught},
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{
        GestureArena, GestureArenaEntry, GestureArenaMember, LiftRole, LiftsContact, MotionFrame,
        MotionRole, PreparedLift,
    },
    gesture::settings::{GestureSettings, GestureSettingsProvider},
    gesture::{ContactPosition, PublishedMove, PublishedPosition, VelocityTracker},
    ids::PointerId,
    pointer::PointerDispatch,
};
use flui_foundation::geometry::Offset;
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use web_time::Instant;

/// Owner-local client of one accepted drag.
/// `end` and `cancel` are terminal. The recognizer never delivers an update
/// after its contact has terminated. Dropping the recognizer retires clients
/// quietly; delivered cancellation is explicit through `cancel()`.
pub trait MultiDragHandle {
    /// Deliver movement on an accepted contact.
    fn update(&self, details: MultiDragUpdateDetails);
    /// Deliver the final contact and event-time velocity.
    fn end(&self, details: MultiDragEndDetails);
    /// Cancel an accepted contact.
    fn cancel(&self);
}
/// Axis used for each contact's movement threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "free motion or one of the two axes of a plane"
)]
pub enum MultiDragAxis {
    /// Admit movement in every direction.
    Free,
    /// Admit horizontal movement.
    Horizontal,
    /// Admit vertical movement.
    Vertical,
}
impl MultiDragAxis {
    /// The part each contact plays in the ownership table (ADR-0208).
    const fn motion_role(self) -> MotionRole {
        match self {
            Self::Free => MotionRole::Free,
            Self::Horizontal => MotionRole::Axial(flui_foundation::geometry::Axis::Horizontal),
            Self::Vertical => MotionRole::Axial(flui_foundation::geometry::Axis::Vertical),
        }
    }
}
/// Factory called after acceptance with the admitted Down position in the
/// receiving node's local coordinates. Updates carry the latest observed local
/// and root positions. Returning `None` rejects that contact.
pub type MultiDragStartCallback =
    Rc<dyn Fn(PointerId, Offset<f64>) -> Option<Rc<dyn MultiDragHandle>>>;
/// A drag made ready for a contact and not started yet: the call starts it and gives its
/// client, or `None`, which rejects the contact.
pub type MultiDragLiftStart = Box<dyn FnOnce() -> Option<Rc<dyn MultiDragHandle>>>;
/// Asked for the drag a contact starts when the platform lifts it, with the same position as
/// [`MultiDragStartCallback`]. It changes nothing: `None` leaves the contact as it was, and the
/// returned start may never be called.
pub type MultiDragLiftCallback = Rc<dyn Fn(PointerId, Offset<f64>) -> Option<MultiDragLiftStart>>;
/// Movement delivered to one drag client.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MultiDragUpdateDetails {
    /// Contact pointer identity.
    pub pointer_id: PointerId,
    /// Observed position in root coordinates.
    pub global_position: Offset<f64>,
    /// Position in receiving-node coordinates.
    pub local_position: Offset<f64>,
    /// Movement since the prior delivered sample.
    pub delta: Offset<f64>,
    /// Movement of this same sample in presentation coordinates.
    pub global_delta: Offset<f64>,
    /// Device kind captured on Down.
    pub kind: PointerKind,
    /// Event-clock timestamp.
    pub timestamp: Instant,
}
/// Terminal contact delivered to a drag client.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MultiDragEndDetails {
    /// Contact pointer identity.
    pub pointer_id: PointerId,
    /// Final observed root-space position.
    pub global_position: Offset<f64>,
    /// Measured velocity in receiving-node local logical coordinates, using the
    /// contact's event clock. The terminal position above is in root space.
    pub velocity: crate::gesture::Velocity,
    /// Device kind captured on Down.
    pub kind: PointerKind,
}

#[derive(Default)]
struct MultiDragCallbacks {
    on_start: Option<MultiDragStartCallback>,
    on_lift: Option<MultiDragLiftCallback>,
}
impl Drop for MultiDragCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_start, on_lift);
    }
}
/// Collects immutable multi-drag policy and its client factory.
pub struct MultiDragGestureRecognizerBuilder {
    arena: GestureArena,
    axis: MultiDragAxis,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    callbacks: MultiDragCallbacks,
}
impl std::fmt::Debug for MultiDragGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiDragGestureRecognizerBuilder")
            .field("axis", &self.axis)
            .finish_non_exhaustive()
    }
}
impl MultiDragGestureRecognizerBuilder {
    /// Set settings captured separately for each Down.
    #[must_use]
    pub fn settings(mut self, settings: impl Into<GestureSettingsProvider>) -> Self {
        self.settings = settings.into();
        self
    }

    /// Admit only contacts of these device kinds, before any arena rule runs
    /// (ADR-0208 rule 1): a pen that draws beside a finger that scrolls. The
    /// full set, the default, admits every device.
    #[must_use]
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = devices;
        self
    }
    /// Set the accepted-contact factory.
    #[must_use]
    pub fn on_start(
        mut self,
        callback: impl Fn(PointerId, Offset<f64>) -> Option<Rc<dyn MultiDragHandle>> + 'static,
    ) -> Self {
        let outgoing = self.callbacks.on_start.replace(Rc::new(callback));
        let mut failure = FirstPanic::new();
        retire_callback(outgoing, &mut failure);
        finish_containment(failure, std::thread::panicking());
        self
    }
    /// Answer a platform that lifts the contacts of its own drag gesture (ADR-0586): what this
    /// makes ready starts in place of [`on_start`](Self::on_start), with no movement delivered
    /// first. Without it a contact is never given to the platform.
    #[must_use]
    pub fn on_lift(
        mut self,
        callback: impl Fn(PointerId, Offset<f64>) -> Option<MultiDragLiftStart> + 'static,
    ) -> Self {
        let outgoing = self.callbacks.on_lift.replace(Rc::new(callback));
        let mut failure = FirstPanic::new();
        retire_callback(outgoing, &mut failure);
        finish_containment(failure, std::thread::panicking());
        self
    }
    /// Build the recognizer on its UI owner.
    #[must_use]
    pub fn build(self) -> Rc<MultiDragGestureRecognizer> {
        Rc::<MultiDragGestureRecognizer>::new_cyclic(|this| {
            let drag: Weak<dyn LiftsContact> = this.clone();
            let lift = if self.callbacks.on_lift.is_some() {
                LiftRole::Drag(drag)
            } else {
                LiftRole::None
            };
            MultiDragGestureRecognizer {
                membership: ArenaMembership::new(self.arena, this.clone())
                    .with_motion_role(self.axis.motion_role())
                    .with_lift(lift),
                axis: self.axis,
                settings: self.settings,
                allowed_devices: self.allowed_devices,
                callbacks: self.callbacks,
                pointers: RefCell::new(ActivePointers::default()),
                generation: Cell::new(0),
            }
        })
    }
}

/// Active per-pointer drag states sorted by `PointerId`, avoiding `BTreeMap`'s
/// 11-slot (~9.5 KiB) leaf allocation on single-pointer `Draggable` contacts.
#[derive(Default)]
struct ActivePointers(Vec<(PointerId, MultiDragPointerState)>);

impl ActivePointers {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn contains_key(&self, pointer: &PointerId) -> bool {
        self.0
            .binary_search_by_key(pointer, |(key, _)| *key)
            .is_ok()
    }

    fn get(&self, pointer: &PointerId) -> Option<&MultiDragPointerState> {
        let at = self.0.binary_search_by_key(pointer, |(key, _)| *key).ok()?;
        Some(&self.0[at].1)
    }

    fn get_mut(&mut self, pointer: &PointerId) -> Option<&mut MultiDragPointerState> {
        let at = self.0.binary_search_by_key(pointer, |(key, _)| *key).ok()?;
        Some(&mut self.0[at].1)
    }

    fn insert(&mut self, pointer: PointerId, state: MultiDragPointerState) {
        match self.0.binary_search_by_key(&pointer, |(key, _)| *key) {
            Ok(at) => self.0[at].1 = state,
            Err(at) => self.0.insert(at, (pointer, state)),
        }
    }

    fn remove(&mut self, pointer: &PointerId) -> Option<MultiDragPointerState> {
        let at = self.0.binary_search_by_key(pointer, |(key, _)| *key).ok()?;
        Some(self.0.remove(at).1)
    }
}

impl IntoIterator for ActivePointers {
    type Item = (PointerId, MultiDragPointerState);
    type IntoIter = std::vec::IntoIter<(PointerId, MultiDragPointerState)>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

/// A start prepared for one lift, taken by the acceptance that follows.
struct ReadyLift(Cell<Option<MultiDragLiftStart>>);

struct MultiDragPointerState {
    id: ContactId,
    initial_position: Offset<f64>,
    /// Root-space Down position, from which the ownership table measures.
    initial_global_position: Offset<f64>,
    last_position: Offset<f64>,
    last_global_position: Offset<f64>,
    kind: PointerKind,
    settings: GestureSettings,
    pending_delta: Offset<f64>,
    pending_global_delta: Offset<f64>,
    accepted: bool,
    client: Option<Rc<dyn MultiDragHandle>>,
    velocity_tracker: VelocityTracker,
    timeline: EventTimeline,
    last_time: Instant,
    arena_entry: GestureArenaEntry,
    /// Published position, smoothed after acceptance when the contact's
    /// settings select it.
    published: PublishedPosition,
    /// What starts when the contact is accepted because the platform lifted it: alive while the
    /// arena gives it the contact.
    lift: Weak<ReadyLift>,
}

/// Recognizes independent drags for all admitted contacts.
pub struct MultiDragGestureRecognizer {
    membership: ArenaMembership,
    axis: MultiDragAxis,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    callbacks: MultiDragCallbacks,
    pointers: RefCell<ActivePointers>,
    generation: Cell<u64>,
}
impl std::fmt::Debug for MultiDragGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiDragGestureRecognizer")
            .field("axis", &self.axis)
            .finish_non_exhaustive()
    }
}
impl MultiDragGestureRecognizer {
    /// Configure the recognizer before shared ownership begins.
    #[must_use]
    pub fn builder(arena: GestureArena, axis: MultiDragAxis) -> MultiDragGestureRecognizerBuilder {
        MultiDragGestureRecognizerBuilder {
            arena,
            axis,
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
            callbacks: MultiDragCallbacks::default(),
        }
    }
    fn is_current(&self, pointer: PointerId, id: ContactId) -> bool {
        self.pointers
            .borrow()
            .get(&pointer)
            .is_some_and(|state| state.id == id)
    }
    fn remove_current(&self, pointer: PointerId, id: ContactId) -> Option<MultiDragPointerState> {
        let mut pointers = self.pointers.borrow_mut();
        if pointers.get(&pointer).is_some_and(|state| state.id == id) {
            pointers.remove(&pointer)
        } else {
            None
        }
    }
    fn finish_pointer(
        &self,
        pointer: PointerId,
        mut state: MultiDragPointerState,
        dispatch: Option<PointerDispatch<'_>>,
        first: &mut FirstPanic,
    ) {
        let retirement = caught(|| {
            if dispatch.is_some_and(|d| matches!(d.local, PointerEvent::Up(_))) {
                state.arena_entry.reject_without_self();
            } else {
                withdraw_cancelled(&state.arena_entry, self.membership.arena());
            }
        });
        keep_first(first, retirement, "multi-drag contact retirement");
        let client = state.client.take();
        if let Some(client) = client.as_ref() {
            let delivered = if let Some(dispatch) =
                dispatch.filter(|d| matches!(d.local, PointerEvent::Up(_)))
            {
                let clock = match catch(|| self.membership.arena().sample_now()) {
                    Ok(now) => now,
                    Err(panic) => {
                        keep_first(first, panic, "multi-drag terminal clock");
                        state.last_time
                    }
                };
                let now = state.timeline.instant(event_time(dispatch.local), clock);
                let details = MultiDragEndDetails {
                    pointer_id: pointer,
                    global_position: dispatch
                        .global
                        .position()
                        .unwrap_or(state.last_global_position),
                    velocity: state.velocity_tracker.velocity_at(now),
                    kind: state.kind,
                };
                caught(|| {
                    invoke_callback(Some(client.clone()), || {}, |client| client.end(details));
                })
            } else {
                caught(|| {
                    invoke_callback(Some(client.clone()), || {}, MultiDragHandle::cancel);
                })
            };
            keep_first(first, delivered, "multi-drag terminal client");
        }
        retire_callback(client, first);
    }
    /// A frame put the finger at another position than the last one did and
    /// brought no reading: a started drag hears the way there.
    fn follow_frame(&self, dispatch: PointerDispatch<'_>) {
        let (Some(pointer), Some(in_frame)) =
            (dispatch.local.pointer_id(), position_in_frame(dispatch))
        else {
            return;
        };
        let (client, update) = {
            let mut pointers = self.pointers.borrow_mut();
            let Some(state) = pointers.get_mut(&pointer) else {
                return;
            };
            let Some(client) = state.client.clone() else {
                return;
            };
            let published = state.published.publish_repeat(in_frame);
            let update = published.map(|PublishedMove { at, delta }| MultiDragUpdateDetails {
                pointer_id: pointer,
                global_position: at.global,
                local_position: at.local,
                delta: delta.to_delta(),
                global_delta: Offset::ZERO,
                kind: state.kind,
                timestamp: state.last_time,
            });
            (client, update)
        };
        Self::tell_update(client, update);
    }
    fn tell_update(client: Rc<dyn MultiDragHandle>, update: Option<MultiDragUpdateDetails>) {
        let mut failure = caught(|| {
            if let Some(update) = update {
                invoke_callback(Some(client.clone()), || {}, |client| client.update(update));
            }
        });
        retire_callback(Some(client), &mut failure);
        finish_containment(failure, std::thread::panicking());
    }
    fn handle_move(&self, dispatch: PointerDispatch<'_>) {
        let Some(pointer) = dispatch.local.pointer_id() else {
            return;
        };
        let (Some(position), Some(global)) =
            (dispatch.local.position(), dispatch.global.position())
        else {
            return;
        };
        let Some(id) = self.pointers.borrow().get(&pointer).map(|state| state.id) else {
            return;
        };
        if !position.dx.is_finite()
            || !position.dy.is_finite()
            || !global.dx.is_finite()
            || !global.dy.is_finite()
        {
            let removed = self.pointers.borrow_mut().remove(&pointer);
            if let Some(state) = removed {
                let mut failure = FirstPanic::new();
                self.finish_pointer(pointer, state, None, &mut failure);
                finish_containment(failure, std::thread::panicking());
            }
            return;
        }
        let history = motion_history(dispatch.local);
        let clock = self.membership.arena().sample_now();
        let (client, update, claim) = {
            let mut pointers = self.pointers.borrow_mut();
            let Some(state) = pointers.get_mut(&pointer).filter(|state| state.id == id) else {
                return;
            };
            for (stamp, position) in history {
                let timestamp = state.timeline.instant(stamp, clock);
                state.velocity_tracker.add_position(timestamp, position);
            }
            let timestamp = state.timeline.instant(event_time(dispatch.local), clock);
            let measured = ContactPosition {
                local: position,
                global,
            };
            let PublishedMove { at, delta } = if state.client.is_some() {
                let in_frame = position_in_frame(dispatch).unwrap_or(measured);
                state.published.publish(timestamp, measured, in_frame)
            } else {
                state.published.follow(position);
                PublishedMove {
                    at: measured,
                    delta: position - state.last_position,
                }
            };
            let delta = delta.to_delta();
            let global_delta = global - state.last_global_position;
            let pending = state.pending_delta + delta;
            let pending_global = state.pending_global_delta + global_delta;
            if !delta.dx.is_finite()
                || !delta.dy.is_finite()
                || !pending.dx.is_finite()
                || !pending.dy.is_finite()
                || !global_delta.dx.is_finite()
                || !global_delta.dy.is_finite()
                || !pending_global.dx.is_finite()
                || !pending_global.dy.is_finite()
            {
                drop(pointers);
                if let Some(state) = self.remove_current(pointer, id) {
                    let mut failure = FirstPanic::new();
                    self.finish_pointer(pointer, state, None, &mut failure);
                    finish_containment(failure, std::thread::panicking());
                }
                return;
            }
            state.last_position = position;
            state.last_global_position = global;
            state.last_time = timestamp;
            state.velocity_tracker.add_position(timestamp, position);
            if let Some(client) = state.client.clone() {
                (
                    Some(client),
                    Some(MultiDragUpdateDetails {
                        pointer_id: pointer,
                        global_position: at.global,
                        local_position: at.local,
                        delta,
                        global_delta,
                        kind: state.kind,
                        timestamp,
                    }),
                    None,
                )
            } else {
                state.pending_delta = pending;
                state.pending_global_delta = pending_global;
                let crossed = super::recognizer::measured_travel(
                    dispatch,
                    state.initial_position,
                    state.initial_global_position,
                )
                .any(|delta| {
                    let movement = match self.axis {
                        MultiDragAxis::Free => delta,
                        MultiDragAxis::Horizontal => Offset::new(delta.dx, 0.0),
                        MultiDragAxis::Vertical => Offset::new(0.0, delta.dy),
                    };
                    state.settings.exceeds_hit_slop(state.kind, movement)
                });
                (
                    None,
                    None,
                    (!state.accepted && crossed).then(|| {
                        (
                            state.arena_entry.clone(),
                            global - state.initial_global_position,
                        )
                    }),
                )
            }
        };
        if let Some(client) = client {
            Self::tell_update(client, update);
        } else if let Some((entry, displacement)) = claim {
            entry.claim_motion(displacement);
        }
    }
    /// Whether `contest` is the one its pointer's tracked contact joined.
    fn tracks_contest(&self, contest: GestureContest) -> bool {
        self.pointers
            .borrow()
            .get(&contest.pointer())
            .is_some_and(|state| state.arena_entry.contest() == contest)
    }

    fn start_accepted_drag(&self, pointer: PointerId) {
        let (id, initial_position, lifted) = {
            let mut pointers = self.pointers.borrow_mut();
            let Some(state) = pointers.get_mut(&pointer) else {
                return;
            };
            if state.accepted {
                return;
            }
            state.accepted = true;
            let lifted = state.lift.upgrade().and_then(|ready| ready.0.take());
            (state.id, state.initial_position, lifted)
        };
        let is_lifted = lifted.is_some();
        let mut client = None;
        let mut failure = if let Some(start) = lifted {
            caught(|| client = start())
        } else {
            let callback = self.callbacks.on_start.clone();
            caught(|| {
                invoke_callback(
                    callback,
                    || {},
                    |callback| {
                        client = callback(pointer, initial_position);
                    },
                );
            })
        };
        if failure.is_held() || client.is_none() {
            if let Some(state) = self.remove_current(pointer, id) {
                self.finish_pointer(pointer, state, None, &mut failure);
            }
            retire_callback(client, &mut failure);
            finish_containment(failure, std::thread::panicking());
            return;
        }
        let Some(client) = client else {
            return;
        };
        let update = {
            let mut pointers = self.pointers.borrow_mut();
            pointers
                .get_mut(&pointer)
                .filter(|state| state.id == id)
                .map(|state| {
                    let update = MultiDragUpdateDetails {
                        pointer_id: pointer,
                        global_position: state.last_global_position,
                        local_position: state.last_position,
                        delta: state.pending_delta,
                        global_delta: state.pending_global_delta,
                        kind: state.kind,
                        timestamp: state.last_time,
                    };
                    state.pending_delta = Offset::ZERO;
                    state.pending_global_delta = Offset::ZERO;
                    state.published.begin(
                        state.last_time,
                        state.last_position,
                        state.last_global_position,
                    );
                    state.client = Some(client.clone());
                    update
                })
        };
        if self.is_current(pointer, id)
            && let Some(update) = update
        {
            // The platform has the item: the movement before its lift stays unsaid.
            if !is_lifted {
                failure = caught(|| {
                    invoke_callback(Some(client.clone()), || {}, |client| client.update(update));
                });
            }
        } else {
            failure = caught(|| {
                invoke_callback(Some(client.clone()), || {}, MultiDragHandle::cancel);
            });
        }
        retire_callback(Some(client), &mut failure);
        finish_containment(failure, std::thread::panicking());
    }
}
impl GestureRecognizer for MultiDragGestureRecognizer {
    fn follows_frames(&self) -> bool {
        true
    }
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    /// A primary Down at a finite position, each drag claimed only past its
    /// slop.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        super::recognizer::primary_down_at_a_point(down)
            .then_some(super::recognizer::DownTake::Motion)
    }
    /// Each contact drags on its own: one finger does it.
    fn gestures(&self) -> flui_foundation::PointerGestures {
        match self.axis {
            MultiDragAxis::Horizontal => flui_foundation::PointerGestures::DRAG_X,
            MultiDragAxis::Vertical => flui_foundation::PointerGestures::DRAG_Y,
            MultiDragAxis::Free => flui_foundation::PointerGestures::DRAG,
        }
    }
    fn add_pointer(&self, dispatch: PointerDispatch<'_>) {
        let Some(pointer) = dispatch.local.pointer_id() else {
            return;
        };
        let _span = tracing::trace_span!(
            target: "flui.input",
            "multidrag.add_pointer",
            pointer = pointer.get().get(),
            event = crate::gesture::observability::GestureEvent::RecognizerAdded.as_str(),
        )
        .entered();
        if self.takes_down(dispatch).is_none() {
            return;
        }
        let (Some(position), Some(global)) =
            (dispatch.local.position(), dispatch.global.position())
        else {
            return;
        };
        let removed = self.pointers.borrow_mut().remove(&pointer);
        if let Some(state) = removed {
            let mut failure = FirstPanic::new();
            self.finish_pointer(pointer, state, None, &mut failure);
            finish_containment(failure, std::thread::panicking());
            if self.pointers.borrow().contains_key(&pointer) {
                return;
            }
        }
        let Some(id) = ContactId::next(&self.generation) else {
            return;
        };
        let settings = self
            .settings
            .snapshot_for(super::recognizer::admission_kind(dispatch.local));
        let clock = self.membership.arena().sample_now();
        if self.pointers.borrow().contains_key(&pointer) {
            return;
        }
        let Some(entry) =
            self.membership
                .join_from(pointer, dispatch.feeder(), MotionFrame::of_down(dispatch))
        else {
            return;
        };
        let PointerEvent::Down(data) = dispatch.local else {
            return;
        };
        let kind = data.pointer.kind;
        let mut timeline = EventTimeline::default();
        let now = timeline.instant(event_time(dispatch.local), clock);
        let mut velocity_tracker =
            VelocityTracker::for_gesture(kind, settings.velocity_estimator());
        velocity_tracker.add_position(now, position);
        let published = PublishedPosition::new(settings.position_smoothing(), position);
        self.pointers.borrow_mut().insert(
            pointer,
            MultiDragPointerState {
                id,
                initial_position: position,
                initial_global_position: global,
                last_position: position,
                last_global_position: global,
                kind,
                settings,
                pending_delta: Offset::ZERO,
                pending_global_delta: Offset::ZERO,
                accepted: false,
                client: None,
                velocity_tracker,
                timeline,
                last_time: now,
                arena_entry: entry,
                published,
                lift: Weak::new(),
            },
        );
    }
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let _span = tracing::trace_span!(
            target: "flui.input",
            "multidrag.handle_event",
            kind = crate::gesture::observability::pointer_event_kind(dispatch.local),
            event = crate::gesture::observability::GestureEvent::EventReceived.as_str(),
        )
        .entered();
        let Some(pointer) = dispatch.local.pointer_id() else {
            return;
        };
        match dispatch.local {
            PointerEvent::Move(movement) if movement.is_repeat() => self.follow_frame(dispatch),
            PointerEvent::Move(_) => self.handle_move(dispatch),
            PointerEvent::Up(_) | PointerEvent::Cancel(_) => {
                let removed = self.pointers.borrow_mut().remove(&pointer);
                if let Some(state) = removed {
                    let mut failure = FirstPanic::new();
                    self.finish_pointer(pointer, state, Some(dispatch), &mut failure);
                    finish_containment(failure, std::thread::panicking());
                }
            }
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        let removed = std::mem::take(&mut *self.pointers.borrow_mut());
        if removed.is_empty() {
            return CancelOutcome::Idle;
        }
        let mut failure = FirstPanic::new();
        for (pointer, state) in removed {
            self.finish_pointer(pointer, state, None, &mut failure);
        }
        finish_containment(failure, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}
impl LiftsContact for MultiDragGestureRecognizer {
    fn prepare_lift(&self, contest: GestureContest) -> Option<PreparedLift> {
        let pointer = contest.pointer();
        let (id, position) = self
            .pointers
            .borrow()
            .get(&pointer)
            .filter(|state| !state.accepted && state.arena_entry.contest() == contest)
            .map(|state| (state.id, state.initial_position))?;
        let prepare = self.callbacks.on_lift.clone()?;
        let start = prepare(pointer, position)?;
        let ready = Rc::new(ReadyLift(Cell::new(Some(start))));
        self.pointers
            .borrow_mut()
            .get_mut(&pointer)
            .filter(|state| state.id == id && !state.accepted)?
            .lift = Rc::downgrade(&ready);
        Some(PreparedLift::new(&ready))
    }
}
impl GestureArenaMember for MultiDragGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        if self.tracks_contest(contest) {
            self.start_accepted_drag(contest.pointer());
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        if !self.tracks_contest(contest) {
            return;
        }
        let pointer = contest.pointer();
        let removed = self.pointers.borrow_mut().remove(&pointer);
        if let Some(state) = removed {
            let mut failure = FirstPanic::new();
            self.finish_pointer(pointer, state, None, &mut failure);
            finish_containment(failure, std::thread::panicking());
        }
    }
}
impl Drop for MultiDragGestureRecognizer {
    fn drop(&mut self) {
        let removed = std::mem::take(self.pointers.get_mut());
        let mut failure = FirstPanic::new();
        for (_, mut state) in removed {
            state.arena_entry.withdraw_deferred();
            retire_callback(state.client.take(), &mut failure);
        }
        finish_containment(failure, std::thread::panicking());
    }
}
