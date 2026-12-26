//! Owner-local held-press recognition, driven by the arena's frame clock.

use super::{
    ArenaMembership, CancelOutcome, ContactEnd, ContactId, PrimaryContact,
    callback_containment::{CallbackSequence, finish_containment, retire_callbacks},
    claims::{Claim, ClaimEnd, Claims},
    recognizer::{
        EventTimeline, GestureRecognizer, event_time, is_primary_down, measured_positions,
        motion_history,
    },
};
use crate::containment::keep_first;
use crate::gesture::details::{LongPressEndDetails, LongPressMoveUpdateDetails};
use crate::gesture::observer::GestureContest;
use crate::{
    containment::{CaughtPanic, FirstPanic, catch, caught},
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{GestureArena, GestureArenaMember},
    gesture::settings::GestureSettingsProvider,
    gesture::{PositionSmoother, VelocityTracker},
    pointer::PointerDispatch,
};
use flui_foundation::geometry::Offset;
use flui_platform::EventTime;
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use web_time::Instant;

/// Callback for initial press contact.
pub type LongPressDownCallback = Rc<dyn Fn(LongPressDownDetails)>;
/// Callback for recognition without contact details.
pub type LongPressSimpleCallback = Rc<dyn Fn()>;
/// Callback for recognition with contact details.
pub type LongPressStartCallback = Rc<dyn Fn(LongPressStartDetails)>;
/// Callback for release-position notification or cancellation.
pub type LongPressCallback = Rc<dyn Fn(LongPressDetails)>;
/// Callback for measured movement after recognition.
pub type LongPressMoveUpdateCallback = Rc<dyn Fn(LongPressMoveUpdateDetails)>;
/// Callback for completed release and its measured terminal velocity.
pub type LongPressEndCallback = Rc<dyn Fn(LongPressEndDetails)>;

/// Initial press contact in root and recognizer coordinates.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LongPressDownDetails {
    /// Root-space position.
    pub global_position: Offset<f64>,
    /// Recognizer-local position.
    pub local_position: Offset<f64>,
    /// Admitted device kind.
    pub kind: PointerKind,
}
/// Contact at recognition time.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LongPressStartDetails {
    /// Root-space position.
    pub global_position: Offset<f64>,
    /// Recognizer-local position.
    pub local_position: Offset<f64>,
    /// Admitted device kind.
    pub kind: PointerKind,
}
/// Latest contact position at release or cancellation.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LongPressDetails {
    /// Root-space position.
    pub global_position: Offset<f64>,
    /// Recognizer-local position.
    pub local_position: Offset<f64>,
    /// Admitted device kind.
    pub kind: PointerKind,
}

#[derive(Default)]
#[expect(
    clippy::struct_field_names,
    reason = "the fields are named after the callbacks they hold, so each keeps its `on_*` name"
)]
struct LongPressCallbacks {
    on_long_press_down: Option<LongPressDownCallback>,
    on_long_press: Option<LongPressSimpleCallback>,
    on_long_press_start: Option<LongPressStartCallback>,
    on_long_press_move_update: Option<LongPressMoveUpdateCallback>,
    on_long_press_up: Option<LongPressCallback>,
    on_long_press_end: Option<LongPressEndCallback>,
    on_long_press_cancel: Option<LongPressCallback>,
}
impl Drop for LongPressCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_long_press_down, on_long_press, on_long_press_start,
            on_long_press_move_update, on_long_press_up, on_long_press_end, on_long_press_cancel);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum LongPressPhase {
    #[default]
    Ready,
    Possible,
    /// Held to its timeout, asking the arena for the contact.
    Asking,
    /// Asked, and waiting for a member that decides first.
    Asked,
    Started,
}
impl LongPressPhase {
    /// A press that moves past the slop now was not one.
    fn awaits_recognition(self) -> bool {
        matches!(self, Self::Possible | Self::Asking | Self::Asked)
    }
}

#[derive(Debug, Default)]
struct LongPressState {
    phase: LongPressPhase,
    /// The contact is won, which may come before the timeout or after it.
    won: bool,
    local: Offset<f64>,
    global: Offset<f64>,
    timeline: EventTimeline,
    velocity_tracker: VelocityTracker,
    /// Post-recognition smoothing of move updates, captured with the settings.
    smoother: Option<PositionSmoother>,
    /// Event-clock time of the latest sample.
    sample_time: Option<Instant>,
}

/// A press that was held to its timeout and released before it won.
struct ReleasedPress {
    start: LongPressStartDetails,
    end: LongPressEndDetails,
}

/// Recognizes a primary contact held within its frozen admission tolerance.
///
/// A press held to its timeout asks for the contact and is announced once it wins. Beside a
/// preferred recognizer that is still undecided it waits, and a contact released meanwhile is
/// announced, start to end, when the win comes.
///
/// Callbacks are configured before creating the owner. For reentry, keep a
/// `Weak` in an external slot; a strong owner in the slot can create a cycle.
pub struct LongPressGestureRecognizer {
    // Contact destruction withdraws silently before callback captures retire.
    contact: PrimaryContact,
    /// Presses released before the arena decided.
    released: Claims<ReleasedPress>,
    /// Counts cancellations, so that one from a callback of a released press ends the ones after it.
    cancellations: Cell<u64>,
    callbacks: LongPressCallbacks,
    state: RefCell<LongPressState>,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}
/// Immutable press policy and callbacks, consumed to create one owner.
#[must_use]
pub struct LongPressGestureRecognizerBuilder {
    arena: GestureArena,
    callbacks: LongPressCallbacks,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}
impl LongPressGestureRecognizerBuilder {
    /// Freeze device-specific gesture policy for contact admission.
    pub fn settings(mut self, settings: impl Into<GestureSettingsProvider>) -> Self {
        self.settings = settings.into();
        self
    }

    /// Admit only contacts of these device kinds, before any arena rule runs
    /// (ADR-0208 rule 1): a pen that draws beside a finger that scrolls. The
    /// full set, the default, admits every device.
    pub fn allowed_devices(mut self, devices: PointerKindSet) -> Self {
        self.allowed_devices = devices;
        self
    }
    /// Called immediately after contact admission.
    pub fn on_long_press_down(mut self, callback: impl Fn(LongPressDownDetails) + 'static) -> Self {
        self.callbacks.on_long_press_down = Some(Rc::new(callback));
        self
    }
    /// Called when the press is recognized.
    pub fn on_long_press(mut self, callback: impl Fn() + 'static) -> Self {
        self.callbacks.on_long_press = Some(Rc::new(callback));
        self
    }
    /// Called after the simple recognition callback while the contact remains current.
    pub fn on_long_press_start(
        mut self,
        callback: impl Fn(LongPressStartDetails) + 'static,
    ) -> Self {
        self.callbacks.on_long_press_start = Some(Rc::new(callback));
        self
    }
    /// Called for movement after recognition, with displacement from Down in
    /// each coordinate space. Unrepresentable displacement cancels the contact.
    pub fn on_long_press_move_update(
        mut self,
        callback: impl Fn(LongPressMoveUpdateDetails) + 'static,
    ) -> Self {
        self.callbacks.on_long_press_move_update = Some(Rc::new(callback));
        self
    }
    /// Called for release after recognition.
    pub fn on_long_press_up(mut self, callback: impl Fn(LongPressDetails) + 'static) -> Self {
        self.callbacks.on_long_press_up = Some(Rc::new(callback));
        self
    }
    /// Called after release while its contact is still current. Velocity uses
    /// measured local samples, the admitted estimator and release event time;
    /// predictions do not contribute and a stationary terminal tail yields zero.
    pub fn on_long_press_end(mut self, callback: impl Fn(LongPressEndDetails) + 'static) -> Self {
        self.callbacks.on_long_press_end = Some(Rc::new(callback));
        self
    }
    /// Called for explicit cancellation or a lost arena competition.
    pub fn on_long_press_cancel(mut self, callback: impl Fn(LongPressDetails) + 'static) -> Self {
        self.callbacks.on_long_press_cancel = Some(Rc::new(callback));
        self
    }
    /// Create the allocation used for dispatch and arena competition.
    #[must_use]
    pub fn build(self) -> Rc<LongPressGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<LongPressGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            LongPressGestureRecognizer {
                contact: PrimaryContact::new(ArenaMembership::new(self.arena, member)),
                released: Claims::default(),
                cancellations: Cell::new(0),
                callbacks: self.callbacks,
                state: RefCell::default(),
                settings: self.settings,
                allowed_devices: self.allowed_devices,
            }
        })
    }
}
impl LongPressGestureRecognizer {
    /// Start immutable owner configuration.
    pub fn builder(arena: GestureArena) -> LongPressGestureRecognizerBuilder {
        LongPressGestureRecognizerBuilder {
            arena,
            callbacks: LongPressCallbacks::default(),
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
        }
    }
    fn details(&self, kind: PointerKind) -> LongPressDetails {
        let state = self.state.borrow();
        LongPressDetails {
            global_position: state.global,
            local_position: state.local,
            kind,
        }
    }
    fn start_details(&self, kind: PointerKind) -> LongPressStartDetails {
        let details = self.details(kind);
        LongPressStartDetails {
            global_position: details.global_position,
            local_position: details.local_position,
            kind,
        }
    }
    fn clock_for(&self, id: ContactId) -> Option<EventTime> {
        match catch(|| self.contact.now()) {
            Ok(now) => self.contact.is_current(id).then_some(now),
            Err(failure) => {
                self.cancel_failed_contact(id, failure);
                None
            }
        }
    }
    fn cancel_failed_contact(&self, id: ContactId, failure: CaughtPanic) {
        let mut first = FirstPanic::from(failure);
        if self.contact.is_current(id) {
            keep_first(
                &mut first,
                caught(|| {
                    self.cancel_contact();
                }),
                "long press clock failure cancellation",
            );
        }
        finish_containment(first, std::thread::panicking());
    }
    fn finish_contact(&self, id: ContactId, end: ContactEnd, first: &mut FirstPanic) {
        if self.contact.is_current(id) {
            keep_first(
                first,
                caught(|| {
                    let _ = self.contact.finish(end);
                }),
                "long press contact completion",
            );
        }
    }
    fn fire_deadline(&self, now: EventTime) {
        self.contact.arena().run_owned_recovery(|recovery| {
            self.fire_deadline_with_recovery(now, recovery);
        });
    }

    fn fire_deadline_with_recovery(
        &self,
        now: EventTime,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) -> bool {
        use flui_foundation::panic::FailureClass;
        let arena = self.contact.arena();
        let mut prepared = None;
        let completed = arena.invoke_with_recovery(FailureClass::Unknown, recovery, |_| {
            let Some(deadline) = self.contact.deadline() else {
                return;
            };
            if now < deadline {
                return;
            }
            let Some(contact) = self.contact.current() else {
                return;
            };
            let mut state = self.state.borrow_mut();
            if state.phase != LongPressPhase::Possible {
                return;
            }
            state.phase = LongPressPhase::Asking;
            prepared = Some(contact.id);
        });
        if !completed {
            return false;
        }
        let Some(id) = prepared else {
            return true;
        };
        arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
            self.contact.disarm_deadline();
        });
        if self.contact.is_current(id) {
            arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                self.contact.ask_with_recovery(scope);
            });
        }
        if self.contact.is_current(id) {
            self.state.borrow_mut().phase = LongPressPhase::Asked;
            self.announce_with_recovery(id, recovery);
        }
        true
    }

    /// Start a press that was held to its timeout, if its contact is won.
    fn announce_with_recovery(
        &self,
        id: ContactId,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) {
        let Some(contact) = self.contact.current().filter(|contact| contact.id == id) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            if state.phase != LongPressPhase::Asked || !state.won {
                return;
            }
            state.phase = LongPressPhase::Started;
            // Move updates smooth from the position the press started at.
            let state = &mut *state;
            if let (Some(smoother), Some(time)) = (state.smoother.as_mut(), state.sample_time) {
                smoother.smooth(time, state.local, state.global);
            }
        }
        let details = self.start_details(contact.kind);
        let arena = self.contact.arena();
        arena.invoke_with_recovery(
            flui_foundation::panic::FailureClass::Delivery,
            recovery,
            |_| {
                let mut notices = CallbackSequence::new();
                if self.contact.is_current(id) {
                    notices.call(self.callbacks.on_long_press.clone(), |callback| callback());
                }
                if self.contact.is_current(id) {
                    notices.call(self.callbacks.on_long_press_start.clone(), |callback| {
                        callback(details);
                    });
                }
                notices.finish();
            },
        );
    }

    /// Announce a press that won after it was released, from its start to its end.
    fn deliver_released(&self, press: ReleasedPress) {
        let up = LongPressDetails {
            global_position: press.end.global_position,
            local_position: press.end.local_position,
            kind: press.end.kind,
        };
        let cancellations = self.cancellations.get();
        let live = || self.cancellations.get() == cancellations;
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_long_press.clone(), |callback| callback());
        if live() {
            notices.call(self.callbacks.on_long_press_start.clone(), |callback| {
                callback(press.start);
            });
        }
        if live() {
            notices.call(self.callbacks.on_long_press_up.clone(), |callback| {
                callback(up);
            });
        }
        if live() {
            notices.call(self.callbacks.on_long_press_end.clone(), |callback| {
                callback(press.end);
            });
        }
        notices.finish();
    }

    /// A released press will not be announced: its contest was lost, or the recognizer cancelled.
    fn drop_released(&self, claim: Claim<ReleasedPress>, end: ClaimEnd) {
        let mut first = FirstPanic::new();
        let press = claim.leave(end, self.contact.arena(), &mut first);
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_long_press_cancel.clone(), |callback| {
            callback(LongPressDetails {
                global_position: press.end.global_position,
                local_position: press.end.local_position,
                kind: press.end.kind,
            });
        });
        keep_first(
            &mut first,
            caught(|| notices.finish()),
            "released long press cancellation",
        );
        finish_containment(first, std::thread::panicking());
    }

    /// End the contact that is down, if there is one.
    fn cancel_contact(&self) -> CancelOutcome {
        let Some(contact) = self.contact.current() else {
            return CancelOutcome::Idle;
        };
        let details = self.details(contact.kind);
        let notify = {
            let mut state = self.state.borrow_mut();
            let notify = state.phase != LongPressPhase::Ready;
            state.phase = LongPressPhase::Ready;
            notify
        };
        let mut first = caught(|| {
            let _ = self.contact.cancel();
        });
        let mut notices = CallbackSequence::new();
        if notify {
            notices.call(self.callbacks.on_long_press_cancel.clone(), |callback| {
                callback(details);
            });
        }
        keep_first(
            &mut first,
            caught(|| notices.finish()),
            "long press cancellation",
        );
        finish_containment(first, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}
impl GestureRecognizer for LongPressGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    /// A primary Down.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        is_primary_down(down.local).then_some(super::recognizer::DownTake::Press)
    }
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        let pointer = down.local.pointer_id();
        let _span = tracing::trace_span!(
            target: "flui.input",
            "long_press.add_pointer",
            pointer = pointer.map_or(0, |id| id.get().get()),
            event = crate::gesture::observability::GestureEvent::RecognizerAdded.as_str(),
        )
        .entered();
        if self.takes_down(down).is_none() {
            return;
        }
        let settings = self
            .settings
            .snapshot_for(super::recognizer::admission_kind(down.local));
        let Ok(id) = self.contact.begin(down, &settings) else {
            return;
        };
        let Some(contact) = self.contact.current().filter(|contact| contact.id == id) else {
            return;
        };
        *self.state.borrow_mut() = LongPressState {
            phase: LongPressPhase::Possible,
            won: false,
            local: contact.local,
            global: contact.global,
            timeline: EventTimeline::default(),
            velocity_tracker: VelocityTracker::for_gesture(
                contact.kind,
                contact.settings.velocity_estimator(),
            ),
            smoother: contact
                .settings
                .position_smoothing()
                .map(PositionSmoother::new),
            sample_time: None,
        };
        let Some(clock) = self.clock_for(id) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let now = state
                .timeline
                .instant(event_time(down.local), self.contact.instant_at(clock));
            state.velocity_tracker.add_position(now, contact.local);
            state.sample_time = Some(now);
        }
        if let Err(failure) = catch(|| {
            self.contact
                .arm_deadline(contact.settings.long_press_timeout())
        }) {
            self.cancel_failed_contact(id, failure);
        }
        if !self.contact.is_current(id) {
            return;
        }
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_long_press_down.clone(), |callback| {
            callback(LongPressDownDetails {
                global_position: contact.global,
                local_position: contact.local,
                kind: contact.kind,
            });
        });
        notices.finish();
    }
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let _span = tracing::trace_span!(
            target: "flui.input",
            "long_press.handle_event",
            kind = crate::gesture::observability::pointer_event_kind(dispatch.local),
            event = crate::gesture::observability::GestureEvent::EventReceived.as_str(),
        )
        .entered();
        let Some(contact) = self.contact.current() else {
            return;
        };
        if dispatch.local.pointer_id() != Some(contact.pointer) {
            return;
        }
        if matches!(dispatch.local, PointerEvent::Move(_) | PointerEvent::Up(_)) {
            let local = dispatch.local.position().unwrap_or(contact.local);
            let global = dispatch.global.position().unwrap_or(contact.global);
            if !local.dx.is_finite()
                || !local.dy.is_finite()
                || !global.dx.is_finite()
                || !global.dy.is_finite()
            {
                self.cancel_contact();
                return;
            }
        }
        let clock = if matches!(dispatch.local, PointerEvent::Move(_) | PointerEvent::Up(_)) {
            let Some(clock) = self.clock_for(contact.id) else {
                return;
            };
            Some(clock)
        } else {
            None
        };
        match dispatch.local {
            PointerEvent::Move(_) => {
                let local = dispatch.local.position().unwrap_or(contact.local);
                let global = dispatch.global.position().unwrap_or(contact.global);
                let phase = self.state.borrow().phase;
                let offset = global - contact.global;
                let local_offset = local - contact.local;
                if !offset.dx.is_finite()
                    || !offset.dy.is_finite()
                    || !local_offset.dx.is_finite()
                    || !local_offset.dy.is_finite()
                    || measured_positions(dispatch.local).any(|position| {
                        let delta = position - contact.local;
                        !delta.dx.is_finite() || !delta.dy.is_finite()
                    })
                {
                    self.cancel_contact();
                    return;
                }
                if phase.awaits_recognition()
                    && contact
                        .measured_travel(dispatch)
                        .any(|travel| contact.settings.exceeds_hit_slop(contact.kind, travel))
                {
                    self.cancel_contact();
                    return;
                }
                // Smoothing shapes only the published move update; the slop
                // check above and the velocity tracker read the raw sample.
                let (published, published_global) = {
                    let mut state = self.state.borrow_mut();
                    let state = &mut *state;
                    state.local = local;
                    state.global = global;
                    let clock = self
                        .contact
                        .instant_at(clock.expect("BUG: Move reads the owner clock"));
                    for (stamp, position) in motion_history(dispatch.local) {
                        let time = state.timeline.instant(stamp, clock);
                        state.velocity_tracker.add_position(time, position);
                    }
                    let time = state.timeline.instant(event_time(dispatch.local), clock);
                    state.velocity_tracker.add_position(time, local);
                    state.sample_time = Some(time);
                    match state.smoother.as_mut() {
                        Some(smoother) if phase == LongPressPhase::Started => {
                            smoother.smooth(time, local, global)
                        }
                        _ => (local, global),
                    }
                };
                if phase == LongPressPhase::Possible {
                    if self.contact.is_current(contact.id) {
                        self.fire_deadline(clock.expect("BUG: Move reads the owner clock"));
                    }
                } else if phase == LongPressPhase::Started {
                    let details = LongPressMoveUpdateDetails {
                        global_position: published_global,
                        local_position: published,
                        offset_from_origin: published_global - contact.global,
                        local_offset_from_origin: published - contact.local,
                        kind: contact.kind,
                    };
                    let mut notices = CallbackSequence::new();
                    notices.call(
                        self.callbacks.on_long_press_move_update.clone(),
                        |callback| callback(details),
                    );
                    notices.finish();
                }
            }
            PointerEvent::Up(_) => {
                let clock = clock.expect("BUG: Up reads the owner clock");
                let strayed = contact
                    .measured_travel(dispatch)
                    .any(|travel| contact.settings.exceeds_hit_slop(contact.kind, travel));
                // A stalled frame or an Up queued before the deadline's poll
                // still ends a press held past its timeout as a long press.
                // A failing recognition callback cannot strand the release:
                // its failure resumes once the contact is finished.
                let due = self.state.borrow().phase == LongPressPhase::Possible
                    && self
                        .contact
                        .deadline()
                        .is_some_and(|deadline| clock >= deadline)
                    && !strayed;
                let mut first = if due {
                    caught(|| self.fire_deadline(clock))
                } else {
                    FirstPanic::new()
                };
                self.contact.disarm_deadline();
                if !self.contact.is_current(contact.id) {
                    finish_containment(first, std::thread::panicking());
                    return;
                }
                let start = self.start_details(contact.kind);
                let (phase, won, velocity) = {
                    let mut state = self.state.borrow_mut();
                    let phase = std::mem::take(&mut state.phase);
                    state.local = dispatch.local.position().unwrap_or(contact.local);
                    state.global = dispatch.global.position().unwrap_or(contact.global);
                    let time = state
                        .timeline
                        .instant(event_time(dispatch.local), self.contact.instant_at(clock));
                    (phase, state.won, state.velocity_tracker.velocity_at(time))
                };
                let details = self.details(contact.kind);
                let end = LongPressEndDetails {
                    global_position: details.global_position,
                    local_position: details.local_position,
                    velocity,
                    kind: contact.kind,
                };
                // Held to its timeout and still waiting for a member that decides first: the press
                // stays in the contest and is announced if it wins.
                if matches!(phase, LongPressPhase::Asking | LongPressPhase::Asked)
                    && !strayed
                    && let Some(entry) = self.contact.entry()
                {
                    let contest = entry.contest();
                    self.released
                        .ask(vec![(entry.clone(), won)], ReleasedPress { start, end });
                    if phase == LongPressPhase::Asking {
                        // The release came from a callback of the deadline, which may not have asked
                        // yet and will not once the contact is gone.
                        keep_first(
                            &mut first,
                            caught(|| entry.ask()),
                            "released long press vote",
                        );
                    }
                    self.finish_contact(contact.id, ContactEnd::Contending, &mut first);
                    keep_first(
                        &mut first,
                        caught(|| {
                            if let Some(press) = self.released.asked(contest) {
                                self.deliver_released(press);
                            }
                        }),
                        "released long press",
                    );
                    finish_containment(first, std::thread::panicking());
                    return;
                }
                let started = phase == LongPressPhase::Started;
                let mut notices = CallbackSequence::new();
                if started {
                    notices.call(self.callbacks.on_long_press_up.clone(), |callback| {
                        callback(details.clone());
                    });
                    if self.contact.is_current(contact.id) {
                        notices.call(self.callbacks.on_long_press_end.clone(), |callback| {
                            callback(end);
                        });
                    }
                }
                keep_first(
                    &mut first,
                    caught(|| notices.finish()),
                    "long press release",
                );
                // A press released before its timeout recognized nothing: it
                // leaves the contest, so the Up sweep cannot hand it the contact.
                let end = if started {
                    ContactEnd::Contending
                } else {
                    ContactEnd::Withdrawn
                };
                self.finish_contact(contact.id, end, &mut first);
                finish_containment(first, std::thread::panicking());
            }
            PointerEvent::Cancel(_) => {
                self.cancel_contact();
            }
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        self.cancellations
            .set(self.cancellations.get().wrapping_add(1));
        let mut outcome = CancelOutcome::Idle;
        let mut first = caught(|| outcome = self.cancel_contact());
        for claim in self.released.take() {
            outcome = CancelOutcome::Cancelled;
            keep_first(
                &mut first,
                caught(|| self.drop_released(claim, ClaimEnd::Cancelled)),
                "released long press cancellation",
            );
        }
        finish_containment(first, std::thread::panicking());
        outcome
    }
}
impl GestureArenaMember for LongPressGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        if let Some(press) = self.released.won(contest) {
            self.deliver_released(press);
            return;
        }
        if !self.contact.tracks_contest(contest) {
            return;
        }
        let Some(contact) = self.contact.current() else {
            return;
        };
        self.state.borrow_mut().won = true;
        self.contact.arena().run_owned_recovery(|recovery| {
            self.announce_with_recovery(contact.id, recovery);
        });
    }
    fn reject_gesture(&self, contest: GestureContest) {
        if let Some(claim) = self.released.lost(contest) {
            self.drop_released(claim, ClaimEnd::Lost);
        } else if self.contact.tracks_contest(contest) {
            self.cancel_contact();
        }
    }
    fn deadline(&self) -> Option<EventTime> {
        self.contact.deadline()
    }
    fn poll_deadline(&self, now: EventTime) {
        self.fire_deadline(now);
    }
    fn poll_deadline_with_recovery(
        &self,
        now: EventTime,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) -> bool {
        self.fire_deadline_with_recovery(now, recovery)
    }
}
impl std::fmt::Debug for LongPressGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("LongPressGestureRecognizer");
        match self.state.try_borrow() {
            Ok(state) => s.field("state", &*state),
            Err(_) => s.field("state", &"<borrowed>"),
        };
        s.field("settings", &self.settings).finish_non_exhaustive()
    }
}
impl std::fmt::Debug for LongPressGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LongPressGestureRecognizerBuilder")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}
