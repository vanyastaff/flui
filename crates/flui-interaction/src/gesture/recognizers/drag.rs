//! Owner-local drag recognition with explicit touch continuation policy.
use super::{
    callback_containment::{
        finish_containment, invoke_callback, retire_callback, retire_callbacks,
    },
    contact::{ArenaMembership, ContactEnd, ContactId, PrimaryContact},
    recognizer::{
        CancelOutcome, EventTimeline, GestureRecognizer, event_time, is_primary_down,
        motion_history, position_in_frame,
    },
};
use crate::containment::FirstPanic;
use crate::gesture::observer::GestureContest;
use crate::{
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{GestureArena, GestureArenaMember, MotionRole},
    gesture::constraints::{AxisLock, DragAxis, on_rail},
    gesture::settings::{GestureSettings, GestureSettingsProvider},
    gesture::{ContactPosition, ForwardWay, PublishedMove, PublishedPosition, VelocityTracker},
    ids::PointerId,
    pointer::PointerDispatch,
};
use flui_foundation::geometry::{Axis, Offset};
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use web_time::Instant;

/// Position used for the initial drag notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DragStartBehavior {
    /// Report the contact's Down position and accumulated initial movement.
    Down,
    /// Report the position at acceptance.
    #[default]
    Start,
}

/// Which contacts may continue one drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum DragPointerStrategy {
    /// The first admitted contact alone produces the drag.
    #[default]
    PrimaryOnly,
    /// Keep the active touch until release, then continue with the earliest
    /// admitted surviving touch from the same device, without a position jump.
    ContinueWithRemaining,
}
/// Details about a newly admitted drag contact.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DragDownDetails {
    /// Root-space contact position.
    pub global_position: Offset<f64>,
    /// Receiving node's contact position.
    pub local_position: Offset<f64>,
    /// Device kind captured at admission.
    pub kind: PointerKind,
    /// The hardware behind the contact, when the platform reports it.
    pub device: Option<flui_platform::input::pointer::DeviceId>,
    /// The input sequence the binding minted at this Down; `None` in an
    /// arena no binding drives.
    pub sequence: Option<flui_foundation::InputSequenceId>,
    /// The press of the contact, as its host names it; `None` where none did.
    pub press: Option<flui_foundation::PressId>,
}
/// Details about an accepted drag.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DragStartDetails {
    /// Root-space initial position.
    pub global_position: Offset<f64>,
    /// Receiving node's initial position.
    pub local_position: Offset<f64>,
    /// Admitted device kind.
    pub kind: PointerKind,
    /// The hardware behind the contact, when the platform reports it.
    pub device: Option<flui_platform::input::pointer::DeviceId>,
    /// The input sequence of the contact that started the drag: the one a
    /// binding minted at its Down; `None` in an arena no binding drives. A
    /// scroll consumer names its deltas by it (ADR-0209 §1).
    pub sequence: Option<flui_foundation::InputSequenceId>,
    /// The press of the contact, as its host names it; `None` where none did.
    pub press: Option<flui_foundation::PressId>,
    /// Event-clock instant at acceptance.
    pub timestamp: Instant,
}
/// Details about movement during an accepted drag.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DragUpdateDetails {
    /// Root-space observed position.
    pub global_position: Offset<f64>,
    /// Receiving node's position.
    pub local_position: Offset<f64>,
    /// Movement since the previous update, projected onto the axis. On one axis
    /// it never goes back before the finger does: where a frame took the finger
    /// for further than it went, the next movement is that much shorter
    /// (ADR-0648).
    pub delta: Offset<f64>,
    /// Unprojected presentation-space movement of this same raw contact
    /// sample: neither position smoothing nor the frame shapes it, and it is
    /// zero in an update that only follows a frame. Switching the active
    /// finger does not introduce a synthetic displacement.
    pub global_delta: Offset<f64>,
    /// Axis component of this update's movement.
    pub primary_delta: f64,
    /// Admitted device kind.
    pub kind: PointerKind,
}

impl DragUpdateDetails {
    /// Create an update from observed positions and axis movement.
    #[must_use]
    pub const fn new(
        global_position: Offset<f64>,
        local_position: Offset<f64>,
        delta: Offset<f64>,
        global_delta: Offset<f64>,
        primary_delta: f64,
        kind: PointerKind,
    ) -> Self {
        Self {
            global_position,
            local_position,
            delta,
            global_delta,
            primary_delta,
            kind,
        }
    }
}
/// Why an accepted drag ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "an accepted drag ends on release or on cancel"
)]
pub enum GestureEndReason {
    /// Pointer release completed the drag.
    Completed,
    /// Cancellation interrupted the drag.
    Cancelled,
}
/// Details about an accepted drag's terminal notification.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DragEndDetails {
    /// Completion or cancellation.
    pub reason: GestureEndReason,
    /// Velocity measured on the event clock.
    pub velocity: Velocity,
    /// Velocity measured from the original presentation-space hardware samples.
    pub global_velocity: Velocity,
    /// Final observed root-space position.
    pub global_position: Offset<f64>,
    /// Final receiving-node position.
    pub local_position: Offset<f64>,
    /// The press of the contact the drag followed last, as its host names it; `None` where none did.
    pub press: Option<flui_foundation::PressId>,
    /// Exact axis component, or the vector magnitude for a free drag.
    /// An unrepresentable free-drag magnitude uses the finite scalar ceiling
    /// `f64::MAX`; the raw vector components remain available in [`Self::velocity`].
    pub primary_velocity: f64,
    fling_velocity: Velocity,
    global_fling_velocity: Velocity,
}
impl DragEndDetails {
    /// Release velocity resolved with the gesture's admitted minimum and maximum.
    ///
    /// The limits read the motion the drag follows: an axial drag's
    /// component on its axis, a railed free drag's on its rail, a free drag's
    /// vector. Cancellation and releases below the minimum give zero. The
    /// maximum caps that magnitude while preserving direction. [`Self::velocity`] remains
    /// the raw finite-component measurement, independent of fling policy. A
    /// component estimate outside the representable range is refused as zero.
    #[must_use]
    pub const fn fling_velocity(&self) -> Velocity {
        self.fling_velocity
    }

    /// [`Self::fling_velocity`] carried into presentation space through the
    /// receiving node's transform, so it keeps the drag's axis, threshold and
    /// cap. Cancellation gives zero.
    ///
    /// The transform is inferred from the release velocity measured in both
    /// spaces, since the dispatch does not carry the hit-test transform: the
    /// mapping is exact for zoom, rotation and translation, and approximate
    /// under a non-uniform scale or a skew.
    #[must_use]
    pub const fn global_fling_velocity(&self) -> Velocity {
        self.global_fling_velocity
    }
}
use crate::gesture::Velocity;
/// Callback for an admitted contact.
pub type DragDownCallback = Rc<dyn Fn(DragDownDetails)>;
/// Callback for arena acceptance.
pub type DragStartCallback = Rc<dyn Fn(DragStartDetails)>;
/// Callback for accepted movement.
pub type DragUpdateCallback = Rc<dyn Fn(DragUpdateDetails)>;
/// Callback for an accepted terminal contact.
pub type DragEndCallback = Rc<dyn Fn(DragEndDetails)>;
/// Callback for a contact cancelled before acceptance.
pub type DragCancelCallback = Rc<dyn Fn()>;

#[derive(Default)]
#[expect(
    clippy::struct_field_names,
    reason = "callback fields name their public notifications"
)]
struct DragCallbacks {
    on_down: Option<DragDownCallback>,
    on_start: Option<DragStartCallback>,
    on_update: Option<DragUpdateCallback>,
    on_end: Option<DragEndCallback>,
    on_cancel: Option<DragCancelCallback>,
}
impl Drop for DragCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_down, on_start, on_update, on_end, on_cancel);
    }
}
fn replace_callback<T: ?Sized>(slot: &mut Option<Rc<T>>, incoming: Rc<T>) {
    let outgoing = slot.replace(incoming);
    let mut failure = FirstPanic::new();
    retire_callback(outgoing, &mut failure);
    finish_containment(failure, std::thread::panicking());
}

/// Collects drag policy and callbacks before shared ownership begins.
/// Callbacks cannot be replaced after [`build`](Self::build).
pub struct DragGestureRecognizerBuilder {
    arena: GestureArena,
    axis: DragAxis,
    start_behavior: DragStartBehavior,
    pointer_strategy: DragPointerStrategy,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    axis_lock: AxisLock,
    callbacks: DragCallbacks,
}
impl std::fmt::Debug for DragGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragGestureRecognizerBuilder")
            .field("axis", &self.axis)
            .field("start_behavior", &self.start_behavior)
            .finish_non_exhaustive()
    }
}
impl DragGestureRecognizerBuilder {
    /// Configure how another touch may continue the same drag.
    #[must_use]
    pub fn pointer_strategy(mut self, strategy: DragPointerStrategy) -> Self {
        self.pointer_strategy = strategy;
        self
    }
    /// Choose settings captured by the first contact and retained by its drag group.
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
    /// Rail a free drag that starts near an axis onto it ([`AxisLock`]): its
    /// deltas and release velocity follow that axis alone. An axial drag is
    /// on its axis already.
    #[must_use]
    pub fn axis_lock(mut self, lock: AxisLock) -> Self {
        self.axis_lock = lock;
        self
    }
    /// Configure the initial-position policy.
    #[must_use]
    pub fn drag_start_behavior(mut self, behavior: DragStartBehavior) -> Self {
        self.start_behavior = behavior;
        self
    }
    /// Set the contact callback.
    #[must_use]
    pub fn on_down(mut self, callback: impl Fn(DragDownDetails) + 'static) -> Self {
        replace_callback(&mut self.callbacks.on_down, Rc::new(callback));
        self
    }
    /// Set the acceptance callback.
    #[must_use]
    pub fn on_start(mut self, callback: impl Fn(DragStartDetails) + 'static) -> Self {
        replace_callback(&mut self.callbacks.on_start, Rc::new(callback));
        self
    }
    /// Set the movement callback.
    #[must_use]
    pub fn on_update(mut self, callback: impl Fn(DragUpdateDetails) + 'static) -> Self {
        replace_callback(&mut self.callbacks.on_update, Rc::new(callback));
        self
    }
    /// Set the accepted terminal callback.
    #[must_use]
    pub fn on_end(mut self, callback: impl Fn(DragEndDetails) + 'static) -> Self {
        replace_callback(&mut self.callbacks.on_end, Rc::new(callback));
        self
    }
    /// Set the unaccepted cancellation callback.
    #[must_use]
    pub fn on_cancel(mut self, callback: impl Fn() + 'static) -> Self {
        replace_callback(&mut self.callbacks.on_cancel, Rc::new(callback));
        self
    }
    /// Build a recognizer belonging to the current UI owner.
    #[must_use]
    pub fn build(self) -> Rc<DragGestureRecognizer> {
        Rc::<DragGestureRecognizer>::new_cyclic(|this| DragGestureRecognizer {
            arena: self.arena,
            this: this.clone(),
            axis: self.axis,
            start_behavior: self.start_behavior,
            pointer_strategy: self.pointer_strategy,
            settings: self.settings,
            allowed_devices: self.allowed_devices,
            axis_lock: self.axis_lock,
            rail: Cell::new(None),
            callbacks: self.callbacks,
            contacts: RefCell::new(Vec::new()),
            active: Cell::new(None),
            started: Cell::new(false),
            last_contact: Cell::new(0),
        })
    }
}

struct DragState {
    accepted: bool,
    /// Whether a measured sample of the contact crossed the slop on this
    /// drag's axis.
    past_slop: bool,
    last_position: Offset<f64>,
    last_global_position: Offset<f64>,
    last_time: Instant,
    timeline: EventTimeline,
    velocity_tracker: VelocityTracker,
    /// Published position, smoothed after acceptance when the contact's
    /// settings select it.
    published: PublishedPosition,
    /// What an axis drag moves of it.
    way: ForwardWay,
    global_timeline: EventTimeline,
    global_velocity_tracker: VelocityTracker,
}

// A contact is the arena member, just as Tap's per-sequence participant is.
// Its exact admission identity prevents old verdicts reaching a reused pointer.
struct DragContact {
    owner: Weak<DragGestureRecognizer>,
    id: ContactId,
    pointer: PointerId,
    device: Option<flui_platform::input::pointer::DeviceId>,
    contact: PrimaryContact,
    state: RefCell<DragState>,
}
// The member is one contact's, so its allocation already names the contest.
impl GestureArenaMember for DragContact {
    fn accept_gesture(&self, contest: GestureContest) {
        if contest.pointer() == self.pointer
            && let Some(owner) = self.owner.upgrade()
        {
            owner.accept_contact(self.pointer, self.id);
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        if contest.pointer() == self.pointer
            && let Some(owner) = self.owner.upgrade()
        {
            owner.reject_contact(self.pointer, self.id);
        }
    }
}

/// Recognizes one drag, using immutable callbacks and policy.
/// An accepted cancellation delivers on_end(Cancelled); an unaccepted
/// cancellation delivers on_cancel. Both leave the recognizer reusable.
pub struct DragGestureRecognizer {
    contacts: RefCell<Vec<Rc<DragContact>>>,
    arena: GestureArena,
    this: Weak<DragGestureRecognizer>,
    active: Cell<Option<ContactId>>,
    started: Cell<bool>,
    last_contact: Cell<u64>,
    axis: DragAxis,
    start_behavior: DragStartBehavior,
    pointer_strategy: DragPointerStrategy,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    axis_lock: AxisLock,
    /// The axis a railed free drag locked onto at its start.
    rail: Cell<Option<Axis>>,
    callbacks: DragCallbacks,
}
impl std::fmt::Debug for DragGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragGestureRecognizer")
            .field("axis", &self.axis)
            .field("start_behavior", &self.start_behavior)
            .field("pointer_strategy", &self.pointer_strategy)
            .finish_non_exhaustive()
    }
}
impl DragGestureRecognizer {
    /// Configure a drag before allocating its shared owner.
    #[must_use]
    pub fn builder(arena: GestureArena, axis: DragAxis) -> DragGestureRecognizerBuilder {
        DragGestureRecognizerBuilder {
            arena,
            axis,
            start_behavior: DragStartBehavior::default(),
            pointer_strategy: DragPointerStrategy::default(),
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
            axis_lock: AxisLock::default(),
            callbacks: DragCallbacks::default(),
        }
    }
    /// Configured axis.
    #[must_use]
    pub fn axis(&self) -> DragAxis {
        self.axis
    }
    /// Configured initial-position policy.
    #[must_use]
    pub fn drag_start_behavior(&self) -> DragStartBehavior {
        self.start_behavior
    }
    fn current(&self, pointer: PointerId) -> Option<Rc<DragContact>> {
        self.contacts
            .borrow()
            .iter()
            .find(|contact| contact.pointer == pointer)
            .cloned()
    }
    fn active_contact(&self) -> Option<Rc<DragContact>> {
        let id = self.active.get()?;
        self.contacts
            .borrow()
            .iter()
            .find(|contact| contact.id == id)
            .cloned()
    }
    fn is_current(&self, contact: &DragContact) -> bool {
        self.contacts
            .borrow()
            .iter()
            .any(|current| current.id == contact.id && current.pointer == contact.pointer)
    }
    fn remove(&self, pointer: PointerId, id: ContactId) -> Option<Rc<DragContact>> {
        let mut contacts = self.contacts.borrow_mut();
        let index = contacts
            .iter()
            .position(|contact| contact.pointer == pointer && contact.id == id)?;
        Some(contacts.remove(index))
    }
    fn project_delta(&self, delta: Offset<f64>) -> Offset<f64> {
        self.project(delta, self.rail.get())
    }
    /// `delta` on this drag's axis, or on `rail` for a railed free drag.
    fn project(&self, delta: Offset<f64>, rail: Option<Axis>) -> Offset<f64> {
        match self.axis {
            DragAxis::Vertical => Offset::new(0.0, delta.dy),
            DragAxis::Horizontal => Offset::new(delta.dx, 0.0),
            DragAxis::Free => on_rail(delta.to_delta(), rail),
        }
    }
    fn primary_delta(&self, delta: Offset<f64>) -> f64 {
        match self.axis {
            DragAxis::Vertical => delta.dy,
            DragAxis::Horizontal => delta.dx,
            DragAxis::Free => delta.dx.hypot(delta.dy),
        }
    }
    /// What a step of `delta` to `at` moves: an axis drag never goes back
    /// before the finger does. A free one ends under the finger, and a
    /// smoothed one guesses nothing: their steps stay as they are.
    fn follow_way(
        &self,
        state: &mut DragState,
        delta: Offset<f64>,
        at: Offset<f64>,
    ) -> Offset<f64> {
        if self.axis == DragAxis::Free || state.published.is_smoothed() {
            return delta;
        }
        let step = state
            .way
            .step(self.primary_delta(delta), self.primary_delta(at));
        match self.axis {
            DragAxis::Horizontal => Offset::new(step, 0.0),
            DragAxis::Vertical | DragAxis::Free => Offset::new(0.0, step),
        }
    }
    fn exceeds_slop(
        &self,
        kind: PointerKind,
        settings: &GestureSettings,
        delta: Offset<f64>,
    ) -> bool {
        if !delta.is_finite() {
            return true;
        }
        match self.axis {
            DragAxis::Free => settings.exceeds_pan_slop_for(kind, delta),
            DragAxis::Vertical => delta.dy.abs() > settings.pan_slop_vertical_for(kind),
            DragAxis::Horizontal => delta.dx.abs() > settings.pan_slop_horizontal_for(kind),
        }
    }
    /// A frame put the finger at another position than the last one did and
    /// brought no reading: an accepted drag publishes the way there, and
    /// nothing else of the drag changes.
    fn follow_frame(&self, tracked: &DragContact, dispatch: PointerDispatch<'_>) {
        let (Some(snapshot), Some(in_frame)) =
            (tracked.contact.current(), position_in_frame(dispatch))
        else {
            return;
        };
        if self.active.get() != Some(tracked.id) || !self.started.get() {
            return;
        }
        let mut state = tracked.state.borrow_mut();
        let Some(PublishedMove { at, delta }) = state.published.publish_repeat(in_frame) else {
            return;
        };
        let delta = self.follow_way(&mut state, self.project_delta(delta), at.local);
        drop(state);
        let details = DragUpdateDetails {
            global_position: at.global,
            local_position: at.local,
            delta,
            global_delta: Offset::ZERO,
            primary_delta: self.primary_delta(delta),
            kind: snapshot.kind,
        };
        invoke_callback(
            self.callbacks.on_update.clone(),
            || {},
            |callback| callback(details),
        );
    }
    fn handle_move(&self, dispatch: PointerDispatch<'_>) {
        let Some(tracked) = dispatch
            .local
            .pointer_id()
            .and_then(|pointer| self.current(pointer))
        else {
            return;
        };
        let Some(snapshot) = tracked.contact.current() else {
            return;
        };
        let (Some(position), Some(global)) =
            (dispatch.local.position(), dispatch.global.position())
        else {
            return;
        };
        if !position.dx.is_finite()
            || !position.dy.is_finite()
            || !global.dx.is_finite()
            || !global.dy.is_finite()
        {
            self.cancel();
            return;
        }
        let history = motion_history(dispatch.local);
        let global_history = motion_history(dispatch.global);
        let clock = self.arena.sample_now();
        if !self.is_current(&tracked) {
            return;
        }
        let active = self.active.get() == Some(tracked.id);
        enum Next {
            Claim(Offset<f64>),
            Begin,
            Wait,
        }
        let (update, claim) = {
            let mut guard = tracked.state.borrow_mut();
            let state = &mut *guard;
            for (stamp, position) in history {
                let timestamp = state.timeline.instant(stamp, clock);
                state.velocity_tracker.add_position(timestamp, position);
            }
            for (stamp, position) in global_history {
                let timestamp = state.global_timeline.instant(stamp, clock);
                state
                    .global_velocity_tracker
                    .add_position(timestamp, position);
            }
            let now = state.timeline.instant(event_time(dispatch.local), clock);
            let global_now = state
                .global_timeline
                .instant(event_time(dispatch.global), clock);
            let publishes = active && self.started.get();
            let measured = ContactPosition {
                local: position,
                global,
            };
            // What is drawn under the finger follows the frame; the slop
            // claim and the velocity trackers read the raw sample.
            let PublishedMove { at, delta } = if publishes {
                let in_frame = position_in_frame(dispatch).unwrap_or(measured);
                state.published.publish(now, measured, in_frame)
            } else {
                state.published.follow(position);
                PublishedMove {
                    at: measured,
                    delta: position - state.last_position,
                }
            };
            let delta = self.project_delta(delta);
            // The raw sample's own root movement: switching the active
            // finger never turns the distance between two contacts into motion.
            let global_delta = global - state.last_global_position;
            if !delta.dx.is_finite()
                || !delta.dy.is_finite()
                || !global_delta.dx.is_finite()
                || !global_delta.dy.is_finite()
                || !self.primary_delta(delta).is_finite()
            {
                drop(guard);
                self.cancel();
                return;
            }
            let delta = if publishes {
                state.way.measure(self.primary_delta(position));
                self.follow_way(state, delta, at.local)
            } else {
                state.way = ForwardWay::from(
                    self.primary_delta(position),
                    self.primary_delta(position - state.last_position),
                );
                delta
            };
            state.last_position = position;
            state.last_global_position = global;
            state.last_time = now;
            state.velocity_tracker.add_position(now, position);
            state
                .global_velocity_tracker
                .add_position(global_now, global);
            let update = publishes.then_some(DragUpdateDetails {
                global_position: at.global,
                local_position: at.local,
                delta,
                global_delta,
                primary_delta: self.primary_delta(delta),
                kind: snapshot.kind,
            });
            let needs_slop = !self.started.get() && !state.past_slop;
            let crossed = needs_slop
                && snapshot
                    .measured_travel(dispatch)
                    .any(|travel| self.exceeds_slop(snapshot.kind, &snapshot.settings, travel));
            state.past_slop |= crossed;
            // The ownership table decides on the displacement accumulated
            // since Down, in root space so every competitor measures alike.
            // A drag the arena already gave the contact starts on its slop.
            let next = if !active || self.started.get() {
                Next::Wait
            } else if !state.accepted {
                if crossed {
                    Next::Claim(global - snapshot.global)
                } else {
                    Next::Wait
                }
            } else if state.past_slop {
                Next::Begin
            } else {
                Next::Wait
            };
            (update, next)
        };
        if let Some(details) = update {
            invoke_callback(
                self.callbacks.on_update.clone(),
                || {},
                |callback| callback(details),
            );
        } else {
            match claim {
                Next::Claim(displacement) => tracked.contact.claim_motion(displacement),
                // Held since its default win: start from Down so the motion
                // up to the slop still reaches the update.
                Next::Begin => self.begin_accepted_drag(&tracked, DragStartBehavior::Down),
                Next::Wait => {}
            }
        }
    }
    /// An accepted drag starts once its contact crossed the slop on its axis:
    /// a drag that wins without competition holds until then, or until
    /// release (ADR-0208 §1).
    fn accept_contact(&self, pointer: PointerId, id: ContactId) {
        let Some(tracked) = self.current(pointer).filter(|contact| contact.id == id) else {
            return;
        };
        let crossed = {
            let mut state = tracked.state.borrow_mut();
            state.accepted = true;
            state.past_slop
        };
        if crossed && self.active.get() == Some(id) {
            self.begin_accepted_drag(&tracked, self.start_behavior);
        }
    }
    fn begin_accepted_drag(&self, tracked: &Rc<DragContact>, behavior: DragStartBehavior) {
        let Some(snapshot) = tracked.contact.current() else {
            return;
        };
        if !self.is_current(tracked) || self.started.get() {
            return;
        }
        let (start, update) = {
            let mut guard = tracked.state.borrow_mut();
            let state = &mut *guard;
            if self.axis == DragAxis::Free {
                self.rail.set(
                    self.axis_lock
                        .rail(snapshot.kind, state.last_position - snapshot.local),
                );
            }
            state.way = ForwardWay::from(
                self.primary_delta(state.last_position),
                self.primary_delta(state.last_position - snapshot.local),
            );
            state.published.begin(
                state.last_time,
                state.last_position,
                state.last_global_position,
            );
            let (local, global) = match behavior {
                DragStartBehavior::Down => (snapshot.local, snapshot.global),
                DragStartBehavior::Start => (state.last_position, state.last_global_position),
            };
            let start = DragStartDetails {
                global_position: global,
                local_position: local,
                kind: snapshot.kind,
                device: snapshot.device,
                sequence: snapshot.sequence,
                press: snapshot.press,
                timestamp: state.last_time,
            };
            let delta = self.project_delta(state.last_position - snapshot.local);
            let global_delta = state.last_global_position - snapshot.global;
            let local_position = snapshot.local + delta;
            let primary_delta = self.primary_delta(delta);
            if behavior == DragStartBehavior::Down
                && (!global_delta.is_finite()
                    || !delta.is_finite()
                    || !local_position.is_finite()
                    || !primary_delta.is_finite())
            {
                drop(guard);
                self.cancel();
                return;
            }
            let update = (behavior == DragStartBehavior::Down && delta != Offset::ZERO).then_some(
                DragUpdateDetails {
                    global_position: state.last_global_position,
                    local_position,
                    delta,
                    global_delta,
                    primary_delta,
                    kind: snapshot.kind,
                },
            );
            (start, update)
        };
        self.started.set(true);
        let mut first = crate::containment::caught(|| {
            invoke_callback(
                self.callbacks.on_start.clone(),
                || {},
                |callback| callback(start),
            );
        });
        if !first.is_held()
            && self.is_current(tracked)
            && self.active.get() == Some(tracked.id)
            && let Some(details) = update
        {
            let candidate = crate::containment::caught(|| {
                invoke_callback(
                    self.callbacks.on_update.clone(),
                    || {},
                    |callback| callback(details),
                );
            });
            crate::containment::keep_first(&mut first, candidate, "drag initial update");
        }
        // Claim remaining contacts only after the active acceptance callback.
        // That callback can cancel the entire sequence or admit a replacement.
        if self.is_current(tracked) {
            let pending: Vec<_> = self
                .contacts
                .borrow()
                .iter()
                .filter(|contact| contact.id != tracked.id && !contact.state.borrow().accepted)
                .cloned()
                .collect();
            for contact in pending {
                if self.is_current(&contact) {
                    let candidate = crate::containment::caught(|| contact.contact.accept());
                    crate::containment::keep_first(
                        &mut first,
                        candidate,
                        "drag remaining contact claim",
                    );
                }
                retire_callback(Some(contact), &mut first);
            }
        }
        finish_containment(first, std::thread::panicking());
    }
    fn release_contact(&self, tracked: Rc<DragContact>) {
        let was_active = self.active.get() == Some(tracked.id);
        let outgoing = self.remove(tracked.pointer, tracked.id);
        let next = was_active
            .then(|| {
                self.contacts
                    .borrow()
                    .iter()
                    .find(|contact| contact.state.borrow().accepted)
                    .cloned()
            })
            .flatten();
        if was_active {
            self.active.set(next.as_ref().map(|contact| contact.id));
        }
        // The successor's own latest position and tracker already establish the
        // baseline. No synthetic move or inter-finger velocity sample is added.
        // A contact the arena never gave this drag leaves its contest.
        let end = if tracked.state.borrow().accepted {
            ContactEnd::Contending
        } else {
            ContactEnd::Withdrawn
        };
        tracked.contact.finish(end);
        drop(outgoing);
        // The successor starts the drag only past its own slop; until then it
        // holds, as a lone default win does, and its crossing begins it.
        let Some(next) = next else {
            return;
        };
        let crossed = next.state.borrow().past_slop;
        if crossed && !self.started.get() && self.is_current(&next) {
            self.begin_accepted_drag(&next, self.start_behavior);
        }
    }
    fn reject_contact(&self, pointer: PointerId, id: ContactId) {
        let Some(tracked) = self.current(pointer).filter(|contact| contact.id == id) else {
            return;
        };
        if self.active.get() == Some(tracked.id) {
            self.terminate(GestureEndReason::Cancelled, None);
        } else if let Some(outgoing) = self.remove(tracked.pointer, tracked.id) {
            outgoing.contact.withdraw();
        }
    }
    fn terminate(
        &self,
        reason: GestureEndReason,
        dispatch: Option<PointerDispatch<'_>>,
    ) -> CancelOutcome {
        let Some(active) = self.active_contact() else {
            return CancelOutcome::Idle;
        };
        let Some(snapshot) = active.contact.current() else {
            return CancelOutcome::Idle;
        };
        // Detach the complete outgoing sequence before clocks, diagnostics,
        // arena verdicts or callbacks can admit a replacement.
        let outgoing = std::mem::take(&mut *self.contacts.borrow_mut());
        self.active.set(None);
        let accepted = self.started.replace(false);
        let rail = self.rail.take();
        let (clock, clock_failure) = match crate::containment::catch(|| self.arena.sample_now()) {
            Ok(now) => (now, FirstPanic::new()),
            Err(failure) => (active.state.borrow().last_time, FirstPanic::from(failure)),
        };
        let (velocity, measured, global_velocity, position, global) = {
            let mut state = active.state.borrow_mut();
            let now = state
                .timeline
                .instant(dispatch.and_then(|d| event_time(d.local)), clock);
            let measured = state.velocity_tracker.velocity_at(now).pixels_per_second;
            let velocity = Velocity::new(on_rail(measured, rail));
            let global_now = state
                .global_timeline
                .instant(dispatch.and_then(|d| event_time(d.global)), clock);
            let global_velocity = state.global_velocity_tracker.velocity_at(global_now);
            let (position, global) = dispatch
                .filter(|d| matches!(d.local, PointerEvent::Up(_)))
                .map_or((state.last_position, state.last_global_position), |d| {
                    (
                        d.local.position().unwrap_or(state.last_position),
                        d.global.position().unwrap_or(state.last_global_position),
                    )
                });
            (velocity, measured, global_velocity, position, global)
        };
        // The fling limits apply to the motion the drag follows: an axial
        // drag's threshold and cap read its axis, never the 2D speed.
        let along = self.project(velocity.pixels_per_second, rail);
        let fling_velocity = if reason == GestureEndReason::Completed {
            snapshot
                .settings
                .resolve_fling_velocity(snapshot.kind, Velocity::new(along))
        } else {
            Velocity::ZERO
        };
        // The transform is read off the same unprojected motion measured in
        // both spaces; a rail applied to one side alone would misread it.
        let global_fling_velocity = Velocity::new(to_root(
            fling_velocity.pixels_per_second,
            measured,
            global_velocity.pixels_per_second,
        ));
        let retire = || {
            let mut first = clock_failure;
            for contact in outgoing {
                let candidate = crate::containment::caught(|| {
                    // An unaccepted drag bows out before pointer-up can sweep
                    // the remaining competition; it must not win by order.
                    // Secondary contacts withdraw rather than abandoning their
                    // own arenas.
                    if contact.id == active.id && reason == GestureEndReason::Completed {
                        contact.contact.finish(if accepted {
                            ContactEnd::Contending
                        } else {
                            ContactEnd::Withdrawn
                        });
                    } else if contact.id == active.id && accepted {
                        contact.contact.cancel();
                    } else {
                        contact.contact.withdraw();
                    }
                });
                crate::containment::keep_first(&mut first, candidate, "drag contact retirement");
                retire_callback(Some(contact), &mut first);
            }
            finish_containment(first, std::thread::panicking());
        };
        if accepted {
            invoke_callback(self.callbacks.on_end.clone(), retire, |callback| {
                callback(DragEndDetails {
                    reason,
                    velocity,
                    global_velocity,
                    local_position: position,
                    global_position: global,
                    primary_velocity: self
                        .primary_delta(velocity.pixels_per_second)
                        .clamp(f64::MIN, f64::MAX),
                    fling_velocity,
                    global_fling_velocity,
                    press: snapshot.press,
                });
            });
        } else {
            invoke_callback(self.callbacks.on_cancel.clone(), retire, |callback| {
                callback();
            });
        }
        CancelOutcome::Cancelled
    }
}
/// `local_vector` carried into root space by the map that took the local
/// release velocity `local` to its root-space measurement `root`.
///
/// The two velocities measure one motion through the hit-test transform, so
/// their complex quotient `root / local` is that transform's linear part,
/// exactly for a similarity (zoom, rotation): the admitted fling is mapped
/// through it rather than the raw root vector rescaled, which would keep a
/// perpendicular component the drag's axis dropped. A still or unmeasurable
/// release maps to zero.
fn to_root(local_vector: Offset<f64>, local: Offset<f64>, root: Offset<f64>) -> Offset<f64> {
    let length = local.dx.hypot(local.dy);
    if !(length.is_finite() && length > 0.0) {
        return Offset::ZERO;
    }
    let (ux, uy) = (local.dx / length, local.dy / length);
    // root / local = (a + ib), divided through by |local| in two steps so
    // neither the product nor the square of a representable speed overflows.
    let a = (root.dx * ux + root.dy * uy) / length;
    let b = (root.dy * ux - root.dx * uy) / length;
    let mapped = Offset::new(
        a * local_vector.dx - b * local_vector.dy,
        b * local_vector.dx + a * local_vector.dy,
    );
    if mapped.is_finite() {
        mapped
    } else {
        Offset::ZERO
    }
}

impl GestureRecognizer for DragGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    fn follows_frames(&self) -> bool {
        true
    }
    fn feeds_scroll_contact(&self) -> bool {
        self.allowed_devices.contains_kind(PointerKind::Trackpad)
    }
    /// A primary Down, claimed only past the drag's slop.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        is_primary_down(down.local).then_some(super::recognizer::DownTake::Motion)
    }
    /// A drag on its axis.
    fn gestures(&self) -> flui_foundation::PointerGestures {
        match self.axis {
            DragAxis::Horizontal => flui_foundation::PointerGestures::DRAG_X,
            DragAxis::Vertical => flui_foundation::PointerGestures::DRAG_Y,
            DragAxis::Free => flui_foundation::PointerGestures::DRAG,
        }
    }
    fn add_pointer(&self, dispatch: PointerDispatch<'_>) {
        if self.takes_down(dispatch).is_none() {
            return;
        }
        let PointerEvent::Down(down) = dispatch.local else {
            return;
        };
        if let Some(existing) = self.current(down.pointer.id) {
            self.cancel();
            if self.active.get().is_some() || self.is_current(&existing) {
                return;
            }
        }
        let settings = if let Some(active) = self.active_contact() {
            let Some(snapshot) = active.contact.current() else {
                return;
            };
            if self.pointer_strategy == DragPointerStrategy::PrimaryOnly
                || snapshot.kind != PointerKind::Touch
                || down.pointer.kind != snapshot.kind
                || down.pointer.device != active.device
            {
                return;
            }
            snapshot.settings
        } else {
            self.settings.snapshot_for(down.pointer.kind)
        };
        let previous = self.active.get();
        let Some(id) = ContactId::next(&self.last_contact) else {
            return;
        };
        let clock = self.arena.sample_now();
        if self.active.get() != previous || self.current(down.pointer.id).is_some() {
            return;
        }
        let mut timeline = EventTimeline::default();
        let now = timeline.instant(event_time(dispatch.local), clock);
        let mut velocity_tracker =
            VelocityTracker::for_gesture(down.pointer.kind, settings.velocity_estimator());
        let mut global_velocity_tracker =
            VelocityTracker::for_gesture(down.pointer.kind, settings.velocity_estimator());
        let Some(position) = dispatch.local.position() else {
            return;
        };
        let Some(global) = dispatch.global.position() else {
            return;
        };
        velocity_tracker.add_position(now, position);
        global_velocity_tracker.add_position(now, global);
        let tracked = Rc::<DragContact>::new_cyclic(|this| DragContact {
            owner: self.this.clone(),
            id,
            pointer: down.pointer.id,
            device: down.pointer.device,
            contact: PrimaryContact::new(
                ArenaMembership::new(self.arena.clone(), this.clone())
                    .with_motion_role(MotionRole::from(self.axis)),
            ),
            state: RefCell::new(DragState {
                accepted: false,
                past_slop: false,
                last_position: position,
                last_global_position: global,
                last_time: now,
                timeline,
                velocity_tracker,
                published: PublishedPosition::new(settings.position_smoothing(), position),
                way: ForwardWay::from(0.0, 0.0),
                global_timeline: timeline,
                global_velocity_tracker,
            }),
        });
        if tracked.contact.begin(dispatch, &settings).is_err() {
            return;
        }
        if self.active.get() != previous || self.current(down.pointer.id).is_some() {
            return;
        }
        self.contacts.borrow_mut().push(tracked.clone());
        if previous.is_none() {
            self.active.set(Some(id));
        }
        let snapshot = tracked.contact.current();
        let (sequence, press) = snapshot.map_or((None, None), |held| (held.sequence, held.press));
        invoke_callback(
            self.callbacks.on_down.clone(),
            || {},
            |callback| {
                callback(DragDownDetails {
                    global_position: global,
                    local_position: position,
                    kind: down.pointer.kind,
                    device: down.pointer.device,
                    sequence,
                    press,
                });
            },
        );
        if self.started.get() && self.is_current(&tracked) {
            tracked.contact.accept();
        }
    }
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let Some(tracked) = dispatch
            .local
            .pointer_id()
            .and_then(|pointer| self.current(pointer))
        else {
            return;
        };
        let active = self.active.get() == Some(tracked.id);
        let has_remaining = self
            .contacts
            .borrow()
            .iter()
            .any(|contact| contact.id != tracked.id && contact.state.borrow().accepted);
        match dispatch.local {
            PointerEvent::Move(movement) if movement.is_repeat() => {
                self.follow_frame(&tracked, dispatch);
            }
            PointerEvent::Move(_) => self.handle_move(dispatch),
            PointerEvent::Up(_) if active && !has_remaining => {
                self.terminate(GestureEndReason::Completed, Some(dispatch));
            }
            PointerEvent::Up(_) => self.release_contact(tracked),
            PointerEvent::Cancel(_) if active => {
                self.terminate(GestureEndReason::Cancelled, Some(dispatch));
            }
            PointerEvent::Cancel(_) => {
                if let Some(outgoing) = self.remove(tracked.pointer, tracked.id) {
                    outgoing.contact.cancel();
                }
            }
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        self.terminate(GestureEndReason::Cancelled, None)
    }
}
impl GestureArenaMember for DragGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        let pointer = contest.pointer();
        if let Some(contact) = self.current(pointer)
            && contact.contact.tracks_contest(contest)
        {
            self.accept_contact(pointer, contact.id);
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        let pointer = contest.pointer();
        if let Some(contact) = self.current(pointer)
            && contact.contact.tracks_contest(contest)
        {
            self.reject_contact(pointer, contact.id);
        }
    }
}
