//! Owner-local held-press recognition, driven by the arena's frame clock.

use super::{
    ArenaMembership, CancelOutcome, ContactEnd, ContactId, ContactSnapshot, PrimaryContact,
    callback_containment::{CallbackSequence, finish_containment, retire_callbacks},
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
    gesture::arena::{GestureArena, GestureArenaMember, LiftRole},
    gesture::settings::GestureSettingsProvider,
    gesture::{PositionSmoother, VelocityTracker},
    pointer::PointerDispatch,
};
use flui_foundation::{PressId, geometry::Offset};
use flui_platform::EventTime;
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::RefCell,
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
    /// The press the gesture was recognized from, as the host named it; `None` for one
    /// no host decoded.
    pub press: Option<PressId>,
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
    /// The press the gesture was recognized from, as the host named it; `None` for one
    /// no host decoded.
    pub press: Option<PressId>,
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
    /// The press the gesture was recognized from, as the host named it; `None` for one
    /// no host decoded.
    pub press: Option<PressId>,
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
    /// Timeout elapsed and arena acceptance was requested; waiting for `accept_gesture`.
    Claiming,
    Started,
}
#[derive(Debug, Default)]
struct LongPressTracking {
    /// Coordinates and sample time `(local, global, start_time)` captured when
    /// the timeout elapsed in `Claiming`, so `on_long_press_start` reports the
    /// start position and `PositionSmoother` seeds at `start_time` even if the
    /// pointer moves before the arena accepts.
    claiming_origin: Option<(Offset<f64>, Offset<f64>, Instant)>,
    timeline: EventTimeline,
    velocity_tracker: VelocityTracker,
    /// Post-recognition smoothing of move updates, captured with the settings.
    smoother: Option<PositionSmoother>,
    /// Event-clock time of the latest sample.
    sample_time: Option<Instant>,
}

#[derive(Debug, Default)]
struct LongPressState {
    phase: LongPressPhase,
    /// Whether the arena has accepted the active contact.
    won: bool,
    local: Offset<f64>,
    global: Offset<f64>,
    tracking: Option<Box<LongPressTracking>>,
}

impl LongPressState {
    #[inline]
    fn tracking_mut(&mut self) -> &mut LongPressTracking {
        self.tracking.get_or_insert_with(Default::default)
    }
}

struct PendingLongPressUp {
    entry: crate::gesture::arena::GestureArenaEntry,
    start_details: LongPressDetails,
    details: LongPressDetails,
    end: LongPressEndDetails,
}

/// Recognizes a primary contact held within its frozen admission tolerance.
///
/// Callbacks are configured before creating the owner. For reentry, keep a
/// `Weak` in an external slot; a strong owner in the slot can create a cycle.
pub struct LongPressGestureRecognizer {
    // Contact destruction withdraws silently before callback captures retire.
    contact: PrimaryContact,
    /// Presses held past their timeout and released before the arena settled
    /// (for example while blocked on `RequireFailure::Second`).
    pending_ups: RefCell<Vec<PendingLongPressUp>>,
    /// Active `PendingLongPressUp` deliveries currently running in
    /// `accept_gesture`, keyed by contest so nested deliveries and reentrant
    /// `cancel()` stay consistent.
    delivering_pending: RefCell<Vec<(GestureContest, LongPressDetails)>>,
    callbacks: LongPressCallbacks,
    state: RefCell<LongPressState>,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<LongPressGestureRecognizer>() <= 416);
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
                contact: PrimaryContact::new(
                    ArenaMembership::new(self.arena, member).with_lift(LiftRole::AwaitsRest),
                ),
                pending_ups: RefCell::new(Vec::new()),
                delivering_pending: RefCell::new(Vec::new()),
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
    fn details(&self, contact: &ContactSnapshot) -> LongPressDetails {
        let state = self.state.borrow();
        LongPressDetails {
            global_position: state.global,
            local_position: state.local,
            kind: contact.kind,
            press: contact.press,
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
                    self.cancel_active();
                }),
                "long press clock failure cancellation",
            );
        }
        finish_containment(first, std::thread::panicking());
    }

    /// Cancel only the active contact, leaving any completed contests waiting
    /// on arena verdicts in `pending_ups` untouched.
    fn cancel_active(&self) -> CancelOutcome {
        self.retire_active(true)
    }

    /// Bow out of the active contact without abandoning competing recognizers
    /// in a self-driven arena (slop excursion or arena rejection).
    fn bow_out_active(&self) -> CancelOutcome {
        self.retire_active(false)
    }

    fn retire_active(&self, cancelled: bool) -> CancelOutcome {
        let Some(contact) = self.contact.current() else {
            return CancelOutcome::Idle;
        };
        let details = self.details(&contact);
        let (notify, old_tracking) = {
            let mut state = self.state.borrow_mut();
            let notify = state.phase != LongPressPhase::Ready;
            state.phase = LongPressPhase::Ready;
            (notify, state.tracking.take())
        };
        drop(old_tracking);
        let mut first = caught(|| {
            if cancelled {
                let _ = self.contact.cancel();
            } else {
                let _ = self.contact.withdraw();
            }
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
            let need_now_instant = {
                let state = self.state.borrow();
                state.phase == LongPressPhase::Possible
                    && !state.won
                    && state
                        .tracking
                        .as_ref()
                        .and_then(|t| t.sample_time)
                        .is_none()
            };
            let now_instant = need_now_instant.then(|| self.contact.instant_at(now));
            if !self.contact.is_current(contact.id) {
                return;
            }
            let details = self.details(&contact);
            let mut state = self.state.borrow_mut();
            if state.phase != LongPressPhase::Possible {
                return;
            }
            let already_won = state.won;
            state.phase = if already_won {
                LongPressPhase::Started
            } else {
                LongPressPhase::Claiming
            };
            let (local, global) = (state.local, state.global);
            if already_won {
                // Move updates smooth from the position the press started at.
                if let Some(tracking) = state.tracking.as_mut()
                    && let (Some(smoother), Some(time)) =
                        (tracking.smoother.as_mut(), tracking.sample_time)
                {
                    smoother.smooth(time, local, global);
                }
            } else {
                let tracking = state.tracking_mut();
                if let Some(start_time) = tracking.sample_time.or(now_instant) {
                    tracking.claiming_origin = Some((local, global, start_time));
                }
            }
            prepared = Some((contact, details, already_won));
        });
        if !completed {
            return false;
        }
        let Some((contact, details, already_won)) = prepared else {
            return true;
        };
        if already_won {
            arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
                self.deliver_start(contact.id, details);
            });
        } else if self.contact.is_current(contact.id) {
            let entry = self.contact.entry();
            arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                self.contact.accept_with_recovery(scope);
                if let Some(entry) = entry {
                    entry.close_if_open_with_recovery(scope);
                }
            });
        }
        // The wake this publishes is host code, which may release the press at once: it finds the
        // press announced, or asked for.
        if self.contact.is_current(contact.id) {
            arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
                self.contact.disarm_deadline();
            });
        }
        true
    }

    fn deliver_start(&self, contact_id: ContactId, details: LongPressDetails) {
        let mut notices = CallbackSequence::new();
        if self.contact.is_current(contact_id) {
            notices.call(self.callbacks.on_long_press.clone(), |callback| callback());
        }
        if self.contact.is_current(contact_id) {
            notices.call(self.callbacks.on_long_press_start.clone(), |callback| {
                callback(LongPressStartDetails {
                    global_position: details.global_position,
                    local_position: details.local_position,
                    kind: details.kind,
                    press: details.press,
                });
            });
        }
        notices.finish();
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
    fn gestures(&self) -> flui_foundation::PointerGestures {
        flui_foundation::PointerGestures::LONG_PRESS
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
        let mut admitted_id = None;
        let mut first = caught(|| {
            self.contact.arena().run_owned_recovery(|recovery| {
                if let Ok(id) = self.contact.begin_with_recovery(down, &settings, recovery) {
                    admitted_id = Some(id);
                }
            });
        });
        let Some(id) = admitted_id else {
            finish_containment(first, std::thread::panicking());
            return;
        };
        let Some(contact) = self.contact.current().filter(|contact| contact.id == id) else {
            finish_containment(first, std::thread::panicking());
            return;
        };
        let old_state = std::mem::replace(
            &mut *self.state.borrow_mut(),
            LongPressState {
                phase: LongPressPhase::Possible,
                won: false,
                local: contact.local,
                global: contact.global,
                tracking: Some(Box::new(LongPressTracking {
                    claiming_origin: None,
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
                })),
            },
        );
        drop(old_state);
        let clock_instant = match catch(|| {
            let clock = self.contact.now();
            self.contact.instant_at(clock)
        }) {
            Ok(instant) if self.contact.is_current(id) => instant,
            Ok(_) => {
                finish_containment(first, std::thread::panicking());
                return;
            }
            Err(failure) => {
                keep_first(&mut first, failure, "long press down clock");
                if self.contact.is_current(id) {
                    keep_first(
                        &mut first,
                        caught(|| {
                            self.cancel_active();
                        }),
                        "long press clock failure cancellation",
                    );
                }
                finish_containment(first, std::thread::panicking());
                return;
            }
        };
        {
            let mut state = self.state.borrow_mut();
            let tracking = state.tracking_mut();
            let now = tracking
                .timeline
                .instant(event_time(down.local), clock_instant);
            tracking.velocity_tracker.add_position(now, contact.local);
            tracking.sample_time = Some(now);
        }
        if let Err(failure) = catch(|| {
            self.contact
                .arm_deadline(contact.settings.long_press_timeout())
        }) {
            keep_first(&mut first, failure, "long press deadline arm");
            if self.contact.is_current(id) {
                keep_first(
                    &mut first,
                    caught(|| {
                        self.cancel_active();
                    }),
                    "long press deadline failure cancellation",
                );
            }
            finish_containment(first, std::thread::panicking());
            return;
        }
        if !self.contact.is_current(id) {
            finish_containment(first, std::thread::panicking());
            return;
        }
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_long_press_down.clone(), |callback| {
            callback(LongPressDownDetails {
                global_position: contact.global,
                local_position: contact.local,
                kind: contact.kind,
                press: contact.press,
            });
        });
        keep_first(
            &mut first,
            caught(|| notices.finish()),
            "long press down callback",
        );
        finish_containment(first, std::thread::panicking());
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
                self.cancel_active();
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
                    self.cancel_active();
                    return;
                }
                if phase == LongPressPhase::Possible
                    && contact
                        .measured_travel(dispatch)
                        .any(|travel| contact.settings.exceeds_hit_slop(contact.kind, travel))
                {
                    self.bow_out_active();
                    return;
                }
                let clock_time = clock.expect("BUG: Move reads the owner clock");
                let clock_instant = match catch(|| self.contact.instant_at(clock_time)) {
                    Ok(instant) if self.contact.is_current(contact.id) => instant,
                    Ok(_) => return,
                    Err(failure) => {
                        self.cancel_failed_contact(contact.id, failure);
                        return;
                    }
                };
                // Smoothing shapes only the published move update; the slop
                // check above and the velocity tracker read the raw sample.
                let (phase, published, published_global) = {
                    let mut state = self.state.borrow_mut();
                    let phase = state.phase;
                    state.local = local;
                    state.global = global;
                    let tracking = state.tracking_mut();
                    for (stamp, position) in motion_history(dispatch.local) {
                        let time = tracking.timeline.instant(stamp, clock_instant);
                        tracking.velocity_tracker.add_position(time, position);
                    }
                    let time = tracking
                        .timeline
                        .instant(event_time(dispatch.local), clock_instant);
                    tracking.velocity_tracker.add_position(time, local);
                    tracking.sample_time = Some(time);
                    let (published, published_global) = match tracking.smoother.as_mut() {
                        Some(smoother) if phase == LongPressPhase::Started => {
                            smoother.smooth(time, local, global)
                        }
                        _ => (local, global),
                    };
                    (phase, published, published_global)
                };
                if phase == LongPressPhase::Possible {
                    if self.contact.is_current(contact.id) {
                        self.fire_deadline(clock_time);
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
                // A stalled frame or an Up queued before the deadline's poll
                // still ends a press held past its timeout as a long press.
                // A failing recognition callback cannot strand the release:
                // its failure resumes once the contact is finished.
                let due = self.state.borrow().phase == LongPressPhase::Possible
                    && self
                        .contact
                        .deadline()
                        .is_some_and(|deadline| clock >= deadline)
                    && !contact
                        .measured_travel(dispatch)
                        .any(|travel| contact.settings.exceeds_hit_slop(contact.kind, travel));
                let mut first = if due {
                    caught(|| self.fire_deadline(clock))
                } else {
                    FirstPanic::new()
                };
                if !self.contact.is_current(contact.id) {
                    finish_containment(first, std::thread::panicking());
                    return;
                }
                keep_first(
                    &mut first,
                    caught(|| self.contact.disarm_deadline()),
                    "long press deadline disarm",
                );
                let mut clock_instant = None;
                keep_first(
                    &mut first,
                    caught(|| {
                        clock_instant = Some(self.contact.instant_at(clock));
                    }),
                    "long press up clock epoch",
                );
                if !self.contact.is_current(contact.id) {
                    finish_containment(first, std::thread::panicking());
                    return;
                }
                let (phase_before, claiming_origin, velocity, old_tracking) = {
                    let mut state = self.state.borrow_mut();
                    let phase_before = state.phase;
                    state.phase = LongPressPhase::Ready;
                    state.local = dispatch.local.position().unwrap_or(contact.local);
                    state.global = dispatch.global.position().unwrap_or(contact.global);
                    let mut old_tracking = state.tracking.take();
                    let (claiming_origin, velocity) = if let Some(tracking) = old_tracking.as_mut()
                    {
                        let claiming_origin = tracking.claiming_origin.take();
                        let velocity = if let Some(instant) = clock_instant {
                            let time = tracking
                                .timeline
                                .instant(event_time(dispatch.local), instant);
                            tracking.velocity_tracker.velocity_at(time)
                        } else if let Some(time) = tracking.sample_time {
                            tracking.velocity_tracker.velocity_at(time)
                        } else {
                            crate::gesture::Velocity::ZERO
                        };
                        (claiming_origin, velocity)
                    } else {
                        (None, crate::gesture::Velocity::ZERO)
                    };
                    (phase_before, claiming_origin, velocity, old_tracking)
                };
                drop(old_tracking);
                let details = self.details(&contact);
                let end = LongPressEndDetails {
                    global_position: details.global_position,
                    local_position: details.local_position,
                    velocity,
                    kind: contact.kind,
                };
                let mut claiming_entry = None;
                let mut notices = CallbackSequence::new();
                if phase_before == LongPressPhase::Started {
                    notices.call(self.callbacks.on_long_press_up.clone(), |callback| {
                        callback(details.clone());
                    });
                    if self.contact.is_current(contact.id) {
                        notices.call(self.callbacks.on_long_press_end.clone(), |callback| {
                            callback(end);
                        });
                    }
                } else if phase_before == LongPressPhase::Claiming
                    && let Some(entry) = self.contact.entry()
                {
                    claiming_entry = Some(entry.clone());
                    let start_details = claiming_origin.map_or_else(
                        || details.clone(),
                        |(local_position, global_position, _)| LongPressDetails {
                            global_position,
                            local_position,
                            kind: contact.kind,
                            press: contact.press,
                        },
                    );
                    self.pending_ups.borrow_mut().push(PendingLongPressUp {
                        entry,
                        start_details,
                        details,
                        end,
                    });
                }
                keep_first(
                    &mut first,
                    caught(|| notices.finish()),
                    "long press release",
                );
                if let Some(entry) = claiming_entry {
                    // Release contact tracking before sweeping a self-driven
                    // arena so synchronous terminal callbacks see `Idle` and
                    // can admit a follow-up contact.
                    if self.contact.is_current(contact.id) {
                        keep_first(
                            &mut first,
                            caught(|| self.contact.stop_tracking()),
                            "long press contact completion",
                        );
                    }
                    if self.contact.arena().sweep_model()
                        == crate::gesture::arena::SweepModel::SelfDriven
                    {
                        keep_first(
                            &mut first,
                            caught(|| entry.sweep()),
                            "long press pending sweep",
                        );
                    }
                } else {
                    // A press released before its timeout recognized nothing: it
                    // leaves the contest, so the Up sweep cannot hand it the contact.
                    let end = if phase_before == LongPressPhase::Started {
                        ContactEnd::Contending
                    } else {
                        ContactEnd::Withdrawn
                    };
                    self.finish_contact(contact.id, end, &mut first);
                }
                finish_containment(first, std::thread::panicking());
            }
            PointerEvent::Cancel(_) => {
                self.cancel_active();
            }
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        let delivering = std::mem::take(&mut *self.delivering_pending.borrow_mut());
        let pending = std::mem::take(&mut *self.pending_ups.borrow_mut());
        let has_contact = self.contact.current().is_some();
        if !has_contact && pending.is_empty() && delivering.is_empty() {
            return CancelOutcome::Idle;
        }
        let mut first = FirstPanic::new();
        if has_contact {
            keep_first(
                &mut first,
                caught(|| {
                    self.cancel_active();
                }),
                "long press active cancellation",
            );
        }
        for (_, details) in delivering {
            let mut notices = CallbackSequence::new();
            notices.call(self.callbacks.on_long_press_cancel.clone(), |callback| {
                callback(details);
            });
            keep_first(
                &mut first,
                caught(|| notices.finish()),
                "long press delivering pending cancellation",
            );
        }
        for pending in pending {
            keep_first(
                &mut first,
                caught(|| pending.entry.reject_without_self()),
                "long press pending arena withdrawal",
            );
            let mut notices = CallbackSequence::new();
            notices.call(self.callbacks.on_long_press_cancel.clone(), |callback| {
                callback(pending.details);
            });
            keep_first(
                &mut first,
                caught(|| notices.finish()),
                "long press pending cancellation",
            );
        }
        finish_containment(first, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}
impl GestureArenaMember for LongPressGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        let pending = {
            let mut slot = self.pending_ups.borrow_mut();
            slot.iter()
                .position(|pending| pending.entry.contest() == contest)
                .map(|index| slot.remove(index))
        };
        if let Some(PendingLongPressUp {
            start_details,
            details,
            end,
            ..
        }) = pending
        {
            struct DeliveringGuard<'a> {
                slot: &'a RefCell<Vec<(GestureContest, LongPressDetails)>>,
                contest: GestureContest,
            }
            impl Drop for DeliveringGuard<'_> {
                fn drop(&mut self) {
                    let mut active = self.slot.borrow_mut();
                    if let Some(pos) = active.iter().position(|(c, _)| *c == self.contest) {
                        active.remove(pos);
                    }
                }
            }
            self.delivering_pending
                .borrow_mut()
                .push((contest, details.clone()));
            let guard = DeliveringGuard {
                slot: &self.delivering_pending,
                contest,
            };
            let still_delivering = || {
                self.delivering_pending
                    .borrow()
                    .iter()
                    .any(|(c, _)| *c == contest)
            };
            let mut notices = CallbackSequence::new();
            notices.call(self.callbacks.on_long_press.clone(), |callback| callback());
            if still_delivering() {
                notices.call(self.callbacks.on_long_press_start.clone(), |callback| {
                    callback(LongPressStartDetails {
                        global_position: start_details.global_position,
                        local_position: start_details.local_position,
                        kind: start_details.kind,
                        press: start_details.press,
                    });
                });
            }
            if still_delivering() {
                notices.call(self.callbacks.on_long_press_up.clone(), |callback| {
                    callback(details.clone());
                });
            }
            let deliver_end = still_delivering();
            drop(guard);
            if deliver_end {
                notices.call(self.callbacks.on_long_press_end.clone(), |callback| {
                    callback(end);
                });
            }
            notices.finish();
            return;
        }
        if self.contact.tracks_contest(contest) {
            let start = {
                let Some(contact) = self.contact.current() else {
                    return;
                };
                let mut state = self.state.borrow_mut();
                state.won = true;
                if state.phase == LongPressPhase::Claiming {
                    state.phase = LongPressPhase::Started;
                    let current_local = state.local;
                    let current_global = state.global;
                    let tracking = state.tracking_mut();
                    let (start_local, start_global, start_time) =
                        match tracking.claiming_origin.take() {
                            Some((local, global, time)) => (local, global, Some(time)),
                            None => (current_local, current_global, tracking.sample_time),
                        };
                    let moved = current_local != start_local || current_global != start_global;
                    let (published, published_global) =
                        if let Some(smoother) = tracking.smoother.as_mut() {
                            if let Some(start_t) = start_time {
                                smoother.smooth(start_t, start_local, start_global);
                            }
                            if moved
                                && let Some(current_t) = tracking.sample_time
                                && start_time.is_none_or(|start_t| current_t > start_t)
                            {
                                smoother.smooth(current_t, current_local, current_global)
                            } else {
                                (current_local, current_global)
                            }
                        } else {
                            (current_local, current_global)
                        };
                    let start_details = LongPressDetails {
                        global_position: start_global,
                        local_position: start_local,
                        kind: contact.kind,
                        press: contact.press,
                    };
                    let move_update = moved.then_some(LongPressMoveUpdateDetails {
                        global_position: published_global,
                        local_position: published,
                        offset_from_origin: published_global - contact.global,
                        local_offset_from_origin: published - contact.local,
                        kind: contact.kind,
                    });
                    Some((contact.id, start_details, move_update))
                } else {
                    None
                }
            };
            if let Some((contact_id, start_details, move_update)) = start {
                let mut first = caught(|| self.deliver_start(contact_id, start_details));
                if let Some(update) = move_update
                    && self.contact.is_current(contact_id)
                {
                    let mut notices = CallbackSequence::new();
                    notices.call(
                        self.callbacks.on_long_press_move_update.clone(),
                        |callback| callback(update),
                    );
                    keep_first(
                        &mut first,
                        caught(|| notices.finish()),
                        "long press deferred move update",
                    );
                }
                finish_containment(first, std::thread::panicking());
            }
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        let pending = {
            let mut slot = self.pending_ups.borrow_mut();
            slot.iter()
                .position(|pending| pending.entry.contest() == contest)
                .map(|index| slot.remove(index))
        };
        if let Some(PendingLongPressUp { details, .. }) = pending {
            let mut notices = CallbackSequence::new();
            notices.call(self.callbacks.on_long_press_cancel.clone(), |callback| {
                callback(details);
            });
            notices.finish();
            return;
        }
        if self.contact.tracks_contest(contest) {
            self.bow_out_active();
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
impl Drop for LongPressGestureRecognizer {
    fn drop(&mut self) {
        for pending in std::mem::take(self.pending_ups.get_mut()) {
            pending.entry.withdraw_deferred();
        }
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
