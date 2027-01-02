//! Two primary taps within one frozen inter-tap window.

use super::{
    callback_containment::{finish_containment, invoke_callback},
    contact::{ArenaMembership, ContactEnd, PrimaryContact},
    recognizer::{CancelOutcome, GestureRecognizer, is_primary_down, slop_travel},
};
use crate::containment::keep_first;
use crate::gesture::observer::GestureContest;
use crate::{
    containment::{FirstPanic, caught},
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{
        GestureArena, GestureArenaEntry, GestureArenaMember, GestureDisposition, MotionFrame,
        SweepModel,
    },
    gesture::settings::{GestureSettings, GestureSettingsProvider},
    pointer::PointerDispatch,
};
use core::time::Duration;
use flui_foundation::{PressId, geometry::Offset};
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::pointer::DeviceId;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

use flui_platform::EventTime;

/// Callback carrying the contact in local and root coordinates.
pub type DoubleTapCallback = Rc<dyn Fn(DoubleTapDetails)>;
/// Position and device kind of a double tap contact.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct DoubleTapDetails {
    /// Position in the root coordinate space.
    pub global_position: Offset<f64>,
    /// Position in the recognizer coordinate space.
    pub local_position: Offset<f64>,
    /// Device kind frozen at admission.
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
struct DoubleTapCallbacks {
    on_double_tap: Option<DoubleTapCallback>,
    on_double_tap_down: Option<DoubleTapCallback>,
    on_double_tap_cancel: Option<DoubleTapCallback>,
}
impl Drop for DoubleTapCallbacks {
    fn drop(&mut self) {
        super::callback_containment::retire_callbacks!(self; on_double_tap, on_double_tap_down, on_double_tap_cancel);
    }
}
/// Configure the recognizer before its callbacks become immutable. Capture a
/// `Weak` through an external slot for callbacks that reach the recognizer.
#[must_use]
pub struct DoubleTapGestureRecognizerBuilder {
    arena: GestureArena,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    callbacks: DoubleTapCallbacks,
}
impl std::fmt::Debug for DoubleTapGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoubleTapGestureRecognizerBuilder")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}
impl DoubleTapGestureRecognizerBuilder {
    /// Freeze gesture settings for contacts admitted by this recognizer.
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
    /// Register a callback before building the recognizer.
    pub fn on_double_tap(mut self, callback: impl Fn(DoubleTapDetails) + 'static) -> Self {
        self.callbacks.on_double_tap = Some(Rc::new(callback));
        self
    }
    /// Register a callback before building the recognizer.
    pub fn on_double_tap_down(mut self, callback: impl Fn(DoubleTapDetails) + 'static) -> Self {
        self.callbacks.on_double_tap_down = Some(Rc::new(callback));
        self
    }
    /// Register a callback before building the recognizer.
    pub fn on_double_tap_cancel(mut self, callback: impl Fn(DoubleTapDetails) + 'static) -> Self {
        self.callbacks.on_double_tap_cancel = Some(Rc::new(callback));
        self
    }
    /// Allocate the owner-local recognizer with immutable callbacks.
    #[must_use]
    pub fn build(self) -> Rc<DoubleTapGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<DoubleTapGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            DoubleTapGestureRecognizer {
                bounce_membership: ArenaMembership::new(self.arena.clone(), member.clone())
                    .holding_contact(),
                contact: PrimaryContact::new(ArenaMembership::new(self.arena, member)),
                gesture: RefCell::new(DoubleTapState::Ready),
                first_entry: RefCell::new(None),
                bounce: RefCell::new(None),
                won: RefCell::default(),
                pending_completions: RefCell::new(Vec::new()),
                settings: self.settings,
                allowed_devices: self.allowed_devices,
                callbacks: self.callbacks,
            }
        })
    }
}

#[derive(Debug, Clone)]
struct WaitingAttempt {
    details: DoubleTapDetails,
    first_up: EventTime,
    deadline: Option<EventTime>,
    settings: GestureSettings,
    device: Option<DeviceId>,
}

#[derive(Debug, Clone)]
enum DoubleTapState {
    Ready,
    FirstDown {
        down_time: Option<EventTime>,
        device: Option<DeviceId>,
    },
    Waiting(Box<WaitingAttempt>),
    SecondDown,
}
/// A completed double tap, and the contests of its two contacts still undecided.
struct PendingDoubleTap {
    entries: smallvec::SmallVec<[GestureArenaEntry; 2]>,
    details: DoubleTapDetails,
}
impl PendingDoubleTap {
    fn owes(&self, contest: GestureContest) -> bool {
        self.entries.iter().any(|entry| entry.contest() == contest)
    }
}

/// Recognizes two primary taps, keeping the first exact arena generation held.
pub struct DoubleTapGestureRecognizer {
    contact: PrimaryContact,
    gesture: RefCell<DoubleTapState>,
    first_entry: RefCell<Option<GestureArenaEntry>>,
    /// Joins a bounced second Down's contest as a hold (ADR-0208 rule 4):
    /// a bounce is not a second tap, and no tap on it wins that contact.
    bounce_membership: ArenaMembership,
    /// The bounced contact's hold, until that contact ends.
    bounce: RefCell<Option<Box<GestureArenaEntry>>>,
    /// Contests of the active attempt the arena has already given this member.
    won: RefCell<smallvec::SmallVec<[GestureContest; 2]>>,
    /// Completed double taps still waiting for the arena to give them a contact (for example
    /// while blocked on `RequireFailure::Second`).
    pending_completions: RefCell<Vec<PendingDoubleTap>>,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
    callbacks: DoubleTapCallbacks,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<DoubleTapGestureRecognizer>() <= 576);
impl std::fmt::Debug for DoubleTapGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DoubleTapGestureRecognizer")
            .field("gesture", &self.gesture.try_borrow().ok())
            .finish_non_exhaustive()
    }
}
impl DoubleTapGestureRecognizer {
    /// Start configuring an owner-local recognizer.
    pub fn builder(arena: GestureArena) -> DoubleTapGestureRecognizerBuilder {
        DoubleTapGestureRecognizerBuilder {
            arena,
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
            callbacks: DoubleTapCallbacks::default(),
        }
    }
    fn details(&self) -> DoubleTapDetails {
        self.contact.current().map_or(
            DoubleTapDetails {
                local_position: Offset::ZERO,
                global_position: Offset::ZERO,
                kind: PointerKind::Touch,
                press: None,
            },
            |contact| DoubleTapDetails {
                local_position: contact.local,
                global_position: contact.global,
                kind: contact.kind,
                press: contact.press,
            },
        )
    }
    fn retire_attempt(&self, details: DoubleTapDetails, cancelled: bool) {
        *self.gesture.borrow_mut() = DoubleTapState::Ready;
        let first_entry = self.first_entry.borrow_mut().take();
        self.deliver_retirement(details, cancelled, first_entry);
    }

    fn deliver_retirement(
        &self,
        details: DoubleTapDetails,
        cancelled: bool,
        first_entry: Option<crate::gesture::arena::GestureArenaEntry>,
    ) {
        let incoming = std::thread::panicking();
        let mut first = caught(|| {
            if cancelled {
                self.contact.cancel();
            } else {
                self.contact.withdraw();
            }
        });
        if let Some(entry) = first_entry {
            let candidate = caught(|| {
                entry.resolve(GestureDisposition::Rejected);
            });
            keep_first(&mut first, candidate, "double tap first rejection");
            // A recognizer that is cancelled lets go in the middle of what cancels it, such as a tree
            // that is going away with the other contenders: the end of its hold settles nothing yet.
            let candidate = caught(|| {
                if cancelled {
                    entry.release_deferred();
                } else {
                    entry.release();
                }
            });
            keep_first(&mut first, candidate, "double tap hold release");
        }
        let candidate = caught(|| {
            invoke_callback(
                self.callbacks.on_double_tap_cancel.clone(),
                || {},
                |callback| callback(details),
            );
        });
        keep_first(&mut first, candidate, "double tap cancellation");
        finish_containment(first, incoming);
    }
    fn tracks_first(&self, contest: GestureContest) -> bool {
        self.first_entry
            .borrow()
            .as_ref()
            .is_some_and(|entry| entry.contest() == contest)
    }
    /// Leave the contests a completed double tap still waits for, and say it is cancelled.
    fn cancel_pending(&self, pending: PendingDoubleTap, first: &mut FirstPanic) {
        for entry in pending.entries {
            keep_first(
                first,
                caught(|| entry.reject_without_self()),
                "double tap pending arena withdrawal",
            );
        }
        keep_first(
            first,
            caught(|| {
                invoke_callback(
                    self.callbacks.on_double_tap_cancel.clone(),
                    || {},
                    |callback| callback(pending.details),
                );
            }),
            "double tap pending cancellation",
        );
    }
    /// Withdraw the hold a bounced contact keeps on its contest.
    fn end_bounce(&self) {
        let bounce = self.bounce.borrow_mut().take();
        if let Some(entry) = bounce {
            entry.reject_without_self();
        }
    }
    /// A bounced contact's own events: its Up or Cancel ends its hold. For a
    /// mouse it reuses the waiting contact's pointer, which already lifted.
    fn bounce_event(&self, event: &PointerEvent) -> bool {
        let tracks = event.pointer_id().is_some_and(|pointer| {
            self.bounce
                .borrow()
                .as_ref()
                .is_some_and(|entry| entry.pointer() == pointer)
        });
        let ends_bounce = match event {
            PointerEvent::Up(data) => {
                data.button() == flui_platform::input::pointer::PointerButton::PRIMARY
            }
            PointerEvent::Cancel(_) => true,
            _ => false,
        };
        if tracks && ends_bounce {
            self.end_bounce();
        }
        tracks
    }
    fn expire(&self, now: EventTime) -> bool {
        let expired = {
            let mut gesture = self.gesture.borrow_mut();
            let due = matches!(
                &*gesture,
                DoubleTapState::Waiting(attempt)
                    if attempt.deadline.is_some_and(|deadline| now >= deadline)
            );
            if due {
                let DoubleTapState::Waiting(attempt) =
                    std::mem::replace(&mut *gesture, DoubleTapState::Ready)
                else {
                    unreachable!("BUG: checked Waiting state");
                };
                Some(attempt.details)
            } else {
                None
            }
        };
        if let Some(details) = expired {
            let first_entry = self.first_entry.borrow_mut().take();
            self.deliver_retirement(details, false, first_entry);
            true
        } else {
            false
        }
    }
    /// Ask for both contests of the finished double tap. It is announced once neither is
    /// undecided, which may be long after the fingers left when a member decides before this one.
    ///
    /// The attempt is over before any verdict is asked for: what the verdicts' callbacks cancel is
    /// the completed double tap where it still waits, and never one that was announced.
    fn complete(&self, details: DoubleTapDetails) {
        let Some(second_entry) = self.contact.entry() else {
            return;
        };
        *self.gesture.borrow_mut() = DoubleTapState::Ready;
        let first_entry = self.first_entry.borrow_mut().take();
        let won = std::mem::take(&mut *self.won.borrow_mut());
        let undecided: smallvec::SmallVec<[GestureArenaEntry; 2]> = first_entry
            .iter()
            .chain([&second_entry])
            .filter(|entry| !won.contains(&entry.contest()))
            .cloned()
            .collect();
        let decided = undecided.is_empty();
        if !decided {
            self.pending_completions
                .borrow_mut()
                .push(PendingDoubleTap {
                    entries: undecided,
                    details: details.clone(),
                });
        }
        let incoming = std::thread::panicking();
        let mut first = caught(|| self.contact.stop_tracking());
        if let Some(entry) = first_entry {
            self.ask_pending(&entry, &mut first);
            let candidate = caught(|| entry.release());
            keep_first(&mut first, candidate, "double tap hold release");
        }
        self.ask_pending(&second_entry, &mut first);
        if decided {
            let candidate = caught(|| {
                invoke_callback(
                    self.callbacks.on_double_tap.clone(),
                    || {},
                    |callback| callback(details),
                );
            });
            keep_first(&mut first, candidate, "double tap completion");
        }
        if self.contact.arena().sweep_model() == SweepModel::SelfDriven {
            let candidate = caught(|| second_entry.sweep());
            keep_first(&mut first, candidate, "double tap contact sweep");
        }
        finish_containment(first, incoming);
    }
    /// Ask for `entry`'s contest where a completed double tap still waits for it.
    fn ask_pending(&self, entry: &GestureArenaEntry, first: &mut FirstPanic) {
        let owed = self
            .pending_completions
            .borrow()
            .iter()
            .any(|pending| pending.owes(entry.contest()));
        if !owed {
            return;
        }
        let candidate = caught(|| entry.resolve(GestureDisposition::Accepted));
        keep_first(first, candidate, "double tap acceptance");
        let candidate = caught(|| entry.close_if_open());
        keep_first(first, candidate, "double tap arena close");
    }
}
impl GestureRecognizer for DoubleTapGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    /// A primary Down with a position.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        (is_primary_down(down.local) && down.local.position().is_some())
            .then_some(super::recognizer::DownTake::Press)
    }
    fn gestures(&self) -> flui_foundation::PointerGestures {
        flui_foundation::PointerGestures::DOUBLE_TAP
    }
    fn add_pointer(&self, dispatch: PointerDispatch<'_>) {
        if self.takes_down(dispatch).is_none() {
            return;
        }
        let PointerEvent::Down(data) = dispatch.local else {
            return;
        };
        let Some(position) = dispatch.local.position() else {
            return;
        };
        let state = self.gesture.borrow().clone();
        let mut admitted_settings = self.settings.snapshot_for(data.pointer.kind);
        let mut failure = FirstPanic::new();
        let mut second = None;
        let mut waiting_contest = None;
        match state {
            DoubleTapState::FirstDown { .. } | DoubleTapState::SecondDown => return,
            DoubleTapState::Waiting(attempt) => {
                let WaitingAttempt {
                    details,
                    first_up,
                    deadline,
                    settings,
                    device,
                } = *attempt;
                let Some(waiting_contact) = self.contact.current() else {
                    return;
                };
                let now = self.contact.now();
                if !self.contact.is_current(waiting_contact.id) {
                    return;
                }
                let global = dispatch
                    .global
                    .position()
                    .unwrap_or(details.global_position);
                if details.kind != data.pointer.kind
                    || device != data.pointer.device
                    || deadline.is_some_and(|deadline| now >= deadline)
                    || settings.exceeds_double_tap_slop(
                        details.kind,
                        slop_travel(
                            position - details.local_position,
                            global - details.global_position,
                        ),
                    )
                {
                    failure = caught(|| self.retire_attempt(details, false));
                } else if now.saturating_duration_since(first_up) < Duration::from_millis(40) {
                    // Contact bounce is not a second tap. Keep the held first
                    // verdict and its timeout; a later Up cannot admit this
                    // Down. The bounce holds its own contest, so no tap on it
                    // wins that contact either: the first tap stays the only
                    // one, and arrives when its verdict does.
                    let idle = self.bounce.borrow().is_none();
                    // The hold's beaten members hear they lost inside the
                    // join, with no borrow of this recognizer held.
                    if idle
                        && let Some(entry) = self.bounce_membership.join_from(
                            data.pointer.id,
                            dispatch.feeder(),
                            MotionFrame::of_down(dispatch),
                        )
                    {
                        let outgoing = self.bounce.borrow_mut().replace(Box::new(entry));
                        if let Some(outgoing) = outgoing {
                            outgoing.reject_without_self();
                        }
                    }
                    return;
                } else {
                    waiting_contest = self
                        .first_entry
                        .borrow()
                        .as_ref()
                        .map(GestureArenaEntry::contest);
                    // The held first generation survives retiring its contact,
                    // unless a callback during finish cancelled or replaced it.
                    failure = caught(|| {
                        self.contact.finish(ContactEnd::Contending);
                    });
                    if waiting_contest.is_some_and(|contest| self.tracks_first(contest))
                        && matches!(*self.gesture.borrow(), DoubleTapState::Waiting(_))
                    {
                        second = Some(details);
                        admitted_settings = settings;
                    }
                }
            }
            DoubleTapState::Ready => {}
        }
        let still_same_waiting = || {
            waiting_contest.is_some_and(|contest| self.tracks_first(contest))
                && matches!(*self.gesture.borrow(), DoubleTapState::Waiting(_))
        };
        let mut down_time = None;
        if second.is_none() && admitted_settings.double_tap_uses_down_time(data.pointer.kind) {
            let candidate = caught(|| {
                down_time = Some(self.contact.now());
            });
            keep_first(&mut failure, candidate, "double tap down clock");
        }
        // Cleanup callbacks may have admitted a replacement contact.
        let mut admitted_id = None;
        if self.contact.current().is_none() {
            if second.is_none() {
                self.won.borrow_mut().clear();
            }
            let candidate = caught(|| {
                self.contact.arena().run_owned_recovery(|recovery| {
                    if let Ok(id) =
                        self.contact
                            .begin_with_recovery(dispatch, &admitted_settings, recovery)
                    {
                        admitted_id = Some(id);
                    }
                });
            });
            keep_first(&mut failure, candidate, "double tap contact begin");
        }
        if admitted_id.is_some_and(|id| self.contact.is_current(id)) {
            let is_second = second.is_some() && still_same_waiting();
            *self.gesture.borrow_mut() = if is_second {
                DoubleTapState::SecondDown
            } else {
                DoubleTapState::FirstDown {
                    down_time,
                    device: data.pointer.device,
                }
            };
            if is_second {
                if let Some(entry) = self.contact.entry() {
                    entry.win_on_release();
                }
                let candidate = caught(|| {
                    invoke_callback(
                        self.callbacks.on_double_tap_down.clone(),
                        || {},
                        |callback| callback(self.details()),
                    );
                });
                keep_first(&mut failure, candidate, "double tap second down");
            }
        } else if let Some(details) = second
            && still_same_waiting()
        {
            // Another member already owns the second contact: a hold on moving content, for
            // one. The first tap waited for a second that cannot come, so the attempt ends here,
            // and with it the hold on the first contest.
            let candidate = caught(|| self.retire_attempt(details, false));
            keep_first(&mut failure, candidate, "double tap refused second down");
        }
        finish_containment(failure, std::thread::panicking());
    }
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        if self.bounce_event(dispatch.local) {
            return;
        }
        let Some(contact) = self.contact.current() else {
            return;
        };
        if !dispatch
            .local
            .pointer_id()
            .is_some_and(|pointer| self.contact.tracks(pointer))
        {
            return;
        }
        let details = DoubleTapDetails {
            local_position: dispatch.local.position().unwrap_or(contact.local),
            global_position: dispatch.global.position().unwrap_or(contact.global),
            kind: contact.kind,
            press: contact.press,
        };
        #[derive(Clone, Copy)]
        enum ActivePress {
            Other,
            FirstDown {
                down_time: Option<EventTime>,
                device: Option<DeviceId>,
            },
            SecondDown,
        }
        let active = match &*self.gesture.borrow() {
            DoubleTapState::FirstDown { down_time, device } => ActivePress::FirstDown {
                down_time: *down_time,
                device: *device,
            },
            DoubleTapState::SecondDown => ActivePress::SecondDown,
            DoubleTapState::Ready | DoubleTapState::Waiting(_) => ActivePress::Other,
        };
        match dispatch.local {
            PointerEvent::Move(_) => {
                if matches!(
                    active,
                    ActivePress::FirstDown { .. } | ActivePress::SecondDown
                ) && contact
                    .measured_travel(dispatch)
                    .any(|travel| contact.settings.exceeds_hit_slop(contact.kind, travel))
                {
                    self.retire_attempt(details, false);
                }
            }
            PointerEvent::Up(data) => {
                if data.button() != flui_platform::input::pointer::PointerButton::PRIMARY {
                    return;
                }
                match active {
                    ActivePress::FirstDown { down_time, device } => {
                        let first_up = self.contact.now();
                        if !self.contact.is_current(contact.id) {
                            return;
                        }
                        let elapsed = down_time.map_or(Duration::ZERO, |down| {
                            first_up.saturating_duration_since(down)
                        });
                        let remaining = contact
                            .settings
                            .double_tap_timeout_for(contact.kind)
                            .checked_sub(elapsed)
                            .unwrap_or(Duration::ZERO);
                        let deadline = self.contact.arm_deadline_at_unpublished(
                            contact.id,
                            first_up.checked_add(remaining),
                        );
                        let entry = self.contact.entry();
                        if let Some(entry) = &entry {
                            entry.hold();
                        }
                        *self.first_entry.borrow_mut() = entry;
                        if self.contact.is_current(contact.id) {
                            *self.gesture.borrow_mut() =
                                DoubleTapState::Waiting(Box::new(WaitingAttempt {
                                    details,
                                    first_up,
                                    deadline,
                                    settings: contact.settings,
                                    device,
                                }));
                            self.contact.publish_deadline(contact.id);
                        }
                    }
                    ActivePress::SecondDown => self.complete(details),
                    ActivePress::Other => {}
                }
            }
            PointerEvent::Cancel(_) => self.retire_attempt(self.details(), true),
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        let pending = std::mem::take(&mut *self.pending_completions.borrow_mut());
        let idle = self.contact.current().is_none()
            && matches!(*self.gesture.borrow(), DoubleTapState::Ready);
        let bounced = self.bounce.borrow().is_some();
        if idle && !bounced && pending.is_empty() {
            return CancelOutcome::Idle;
        }
        // Cancellation ends everything this recognizer holds, the hold on a
        // bounced contact and any arena-blocked completions included; an
        // expiring attempt leaves that hold to the contact's own end.
        let mut first = if idle {
            FirstPanic::new()
        } else {
            caught(|| self.retire_attempt(self.details(), true))
        };
        for pending in pending {
            self.cancel_pending(pending, &mut first);
        }
        keep_first(
            &mut first,
            caught(|| self.end_bounce()),
            "double tap bounce withdrawal",
        );
        finish_containment(first, std::thread::panicking());
        CancelOutcome::Cancelled
    }
}
impl GestureArenaMember for DoubleTapGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        let completed = {
            let mut slot = self.pending_completions.borrow_mut();
            slot.iter()
                .position(|pending| pending.owes(contest))
                .map(|index| {
                    let entries = &mut slot[index].entries;
                    entries.retain(|entry| entry.contest() != contest);
                    if entries.is_empty() {
                        Some(slot.remove(index).details)
                    } else {
                        None
                    }
                })
        };
        match completed {
            Some(Some(details)) => invoke_callback(
                self.callbacks.on_double_tap.clone(),
                || {},
                |callback| callback(details),
            ),
            None if self.contact.tracks_contest(contest) || self.tracks_first(contest) => {
                self.won.borrow_mut().push(contest);
            }
            Some(None) | None => {}
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        // A moving member that takes a bounced contact ends only its hold.
        let bounce = self
            .bounce
            .borrow()
            .as_ref()
            .is_some_and(|entry| entry.contest() == contest);
        if bounce {
            self.bounce.borrow_mut().take();
            return;
        }
        let pending = {
            let mut slot = self.pending_completions.borrow_mut();
            slot.iter()
                .position(|pending| pending.owes(contest))
                .map(|index| slot.remove(index))
        };
        if let Some(mut pending) = pending {
            pending.entries.retain(|entry| entry.contest() != contest);
            let mut first = FirstPanic::new();
            self.cancel_pending(pending, &mut first);
            finish_containment(first, std::thread::panicking());
            return;
        }
        if self.contact.tracks_contest(contest) || self.tracks_first(contest) {
            self.retire_attempt(self.details(), false);
        }
    }
    fn deadline(&self) -> Option<EventTime> {
        self.contact.deadline()
    }
    fn poll_deadline(&self, now: EventTime) {
        self.expire(now);
    }
    fn poll_deadline_with_recovery(
        &self,
        now: EventTime,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) -> bool {
        use flui_foundation::panic::FailureClass;
        let arena = self.contact.arena();
        let mut prepared = None;
        let completed = arena.invoke_with_recovery(FailureClass::Unknown, recovery, |_| {
            let mut gesture = self.gesture.borrow_mut();
            let due = matches!(
                &*gesture,
                DoubleTapState::Waiting(attempt)
                    if attempt.deadline.is_some_and(|deadline| now >= deadline)
            );
            if due {
                let DoubleTapState::Waiting(attempt) =
                    std::mem::replace(&mut *gesture, DoubleTapState::Ready)
                else {
                    unreachable!("BUG: checked Waiting state");
                };
                let first_entry = self.first_entry.borrow_mut().take();
                prepared = Some((attempt.details, first_entry));
            }
        });
        if !completed {
            return false;
        }
        if let Some((details, first_entry)) = prepared {
            arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                self.contact.withdraw_with_recovery(scope);
            });
            if let Some(entry) = first_entry {
                arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                    entry.resolve_with_recovery(GestureDisposition::Rejected, scope);
                });
                arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                    entry.release_with_recovery(scope);
                });
            }
            arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
                let mut notices = super::callback_containment::CallbackSequence::new();
                notices.call(self.callbacks.on_double_tap_cancel.clone(), |callback| {
                    callback(details);
                });
                notices.finish();
            });
        }
        true
    }
}
impl Drop for DoubleTapGestureRecognizer {
    fn drop(&mut self) {
        if let Some(entry) = self.contact.entry() {
            entry.withdraw_deferred();
        }
        if let Some(entry) = self.first_entry.get_mut().take() {
            entry.release_deferred();
            entry.withdraw_deferred();
        }
        if let Some(entry) = self.bounce.get_mut().take() {
            entry.withdraw_deferred();
        }
        for pending in std::mem::take(self.pending_completions.get_mut()) {
            for entry in pending.entries {
                entry.withdraw_deferred();
            }
        }
        // Fields then drop in declaration order: contact first, callbacks last.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::make_down_event_for_id;
    use crate::gesture::recognizers::contact::ArenaMembership;
    use crate::ids::PointerId;
    use std::cell::Cell;

    struct DummyMember;
    impl GestureArenaMember for DummyMember {
        fn accept_gesture(&self, _: GestureContest) {}
        fn reject_gesture(&self, _: GestureContest) {}
    }

    #[test]
    fn reject_from_unrelated_contest_keeps_active_double_tap_attempt() {
        let arena = GestureArena::new();
        let cancelled = Rc::new(Cell::new(0_usize));
        let cancelled_cb = Rc::clone(&cancelled);
        let recognizer = DoubleTapGestureRecognizer::builder(arena.clone())
            .on_double_tap_cancel(move |_| cancelled_cb.set(cancelled_cb.get() + 1))
            .build();

        let dummy: Rc<dyn GestureArenaMember> = Rc::new(DummyMember);
        let p_unrelated = PointerId::try_from(99_u64).unwrap();
        let unrelated_entry = ArenaMembership::new(arena, Rc::downgrade(&dummy))
            .join(p_unrelated)
            .expect("dummy joins");
        let unrelated_contest = unrelated_entry.contest();

        let p1 = PointerId::try_from(1_u64).unwrap();
        let down = make_down_event_for_id(p1, Offset::new(20.0, 20.0), PointerKind::Touch).unwrap();
        recognizer.add_pointer(PointerDispatch::at_root(&down));
        assert!(recognizer.contact.current().is_some());

        recognizer.reject_gesture(unrelated_contest);
        assert!(
            recognizer.contact.current().is_some() && cancelled.get() == 0,
            "reject_gesture for an unrelated contest must not retire the active double-tap contact"
        );
    }
}
