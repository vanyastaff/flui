//! Owner-local recognition of a tap involving several pointer contacts.

use super::{
    ArenaMembership, CancelOutcome, ContactId,
    callback_containment::{
        CallbackSequence, finish_containment, retire_callbacks, withdraw_cancelled,
        withdraw_cancelled_with_recovery,
    },
    claims::{Claim, ClaimEnd, Claims},
    recognizer::{GestureRecognizer, measured_travel},
};
use crate::containment::keep_first;
use crate::gesture::observer::GestureContest;
use crate::{
    containment::{FirstPanic, caught},
    events::{PointerEvent, PointerEventExt, PointerKind},
    gesture::arena::{
        GestureArena, GestureArenaEntry, GestureArenaMember, GestureDeadlineRegistration,
        GestureDisposition,
    },
    gesture::settings::{GestureSettings, GestureSettingsProvider},
    ids::PointerId,
    pointer::PointerDispatch,
};
use core::time::Duration;
use flui_foundation::geometry::Offset;
use flui_platform::input::capabilities::PointerKindSet;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::{Rc, Weak},
};

use flui_platform::EventTime;

/// Callback for completion or cancellation of a multi-contact tap.
pub type MultiTapCallback = Rc<dyn Fn(MultiTapDetails)>;
/// Positions and device kind of a multi-contact tap.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MultiTapDetails {
    /// Number of admitted contacts.
    pub pointer_count: usize,
    /// Initial local positions in pointer identity order.
    pub positions: Vec<Offset<f64>>,
    /// Center of the admitted positions.
    pub center: Offset<f64>,
    /// Kind of the first admitted contact.
    pub kind: PointerKind,
}
#[derive(Default)]
struct MultiTapCallbacks {
    on_multi_tap: Option<MultiTapCallback>,
    on_multi_tap_cancel: Option<MultiTapCallback>,
}
impl Drop for MultiTapCallbacks {
    fn drop(&mut self) {
        retire_callbacks!(self; on_multi_tap, on_multi_tap_cancel);
    }
}
struct PointerContact {
    initial: Offset<f64>,
    initial_global: Offset<f64>,
    kind: PointerKind,
    down: bool,
    entry: GestureArenaEntry,
    won: bool,
}
struct MultiTapSequence {
    id: ContactId,
    contacts: BTreeMap<PointerId, PointerContact>,
    kind: PointerKind,
    settings: GestureSettings,
    deadline: Option<EventTime>,
    deadline_registration: Option<GestureDeadlineRegistration>,
}

/// Recognizes a tap after all required contacts have been released.
///
/// Callbacks are immutable after construction. Capture a `Weak` in an external
/// slot for reentry; storing a strong owner in that slot can form a cycle.
pub struct MultiTapGestureRecognizer {
    membership: ArenaMembership,
    sequence: RefCell<Option<MultiTapSequence>>,
    /// Taps completed before the arena decided their contests.
    completed: Claims<MultiTapDetails>,
    last_id: Cell<u64>,
    callbacks: MultiTapCallbacks,
    required_pointer_count: usize,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}
/// Immutable multi-tap policy and callbacks, consumed to create one owner.
#[must_use]
pub struct MultiTapGestureRecognizerBuilder {
    arena: GestureArena,
    callbacks: MultiTapCallbacks,
    required_pointer_count: usize,
    settings: GestureSettingsProvider,
    allowed_devices: PointerKindSet,
}
impl MultiTapGestureRecognizerBuilder {
    /// Freeze gesture settings at admission.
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
    /// Called once all required contacts released and the tap won each of them.
    pub fn on_multi_tap(mut self, callback: impl Fn(MultiTapDetails) + 'static) -> Self {
        self.callbacks.on_multi_tap = Some(Rc::new(callback));
        self
    }
    /// Called on explicit cancellation, timeout, or lost arena competition.
    pub fn on_multi_tap_cancel(mut self, callback: impl Fn(MultiTapDetails) + 'static) -> Self {
        self.callbacks.on_multi_tap_cancel = Some(Rc::new(callback));
        self
    }
    /// Create the allocation used for dispatch and every pointer's competition.
    #[must_use]
    pub fn build(self) -> Rc<MultiTapGestureRecognizer> {
        Rc::new_cyclic(|this: &Weak<MultiTapGestureRecognizer>| {
            let member: Weak<dyn GestureArenaMember> = this.clone();
            MultiTapGestureRecognizer {
                membership: ArenaMembership::new(self.arena, member),
                sequence: RefCell::new(None),
                completed: Claims::default(),
                last_id: Cell::new(0),
                callbacks: self.callbacks,
                required_pointer_count: self.required_pointer_count,
                settings: self.settings,
                allowed_devices: self.allowed_devices,
            }
        })
    }
}
/// How many contacts a multi-contact tap takes: two or more, because one
/// contact is a tap.
///
/// ```rust
/// use flui_interaction::gesture::MultiTapCount;
///
/// assert_eq!(MultiTapCount::TWO.get(), 2);
/// assert_eq!(MultiTapCount::try_from(3).map(MultiTapCount::get), Ok(3));
/// assert!(MultiTapCount::try_from(1).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MultiTapCount(usize);

impl MultiTapCount {
    /// A two-contact tap.
    pub const TWO: Self = Self(2);
    /// A three-contact tap.
    pub const THREE: Self = Self(3);

    /// The count, or `None` below two.
    #[must_use]
    pub const fn try_new(contacts: usize) -> Option<Self> {
        if contacts >= 2 {
            Some(Self(contacts))
        } else {
            None
        }
    }

    /// How many contacts the tap takes.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// A multi-contact tap count below two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a multi-contact tap takes at least 2 contacts, not {contacts}; one contact is a tap")]
pub struct MultiTapCountError {
    contacts: usize,
}

impl MultiTapCountError {
    /// The refused count.
    #[must_use]
    pub fn contacts(&self) -> usize {
        self.contacts
    }
}

impl TryFrom<usize> for MultiTapCount {
    type Error = MultiTapCountError;

    fn try_from(contacts: usize) -> Result<Self, Self::Error> {
        Self::try_new(contacts).ok_or(MultiTapCountError { contacts })
    }
}

impl From<MultiTapCount> for usize {
    fn from(count: MultiTapCount) -> Self {
        count.get()
    }
}

impl MultiTapGestureRecognizer {
    /// Start immutable owner configuration for a tap of `contacts` contacts.
    pub fn builder(
        arena: GestureArena,
        contacts: MultiTapCount,
    ) -> MultiTapGestureRecognizerBuilder {
        MultiTapGestureRecognizerBuilder {
            arena,
            required_pointer_count: contacts.get(),
            callbacks: MultiTapCallbacks::default(),
            settings: GestureSettingsProvider::default(),
            allowed_devices: PointerKindSet::all(),
        }
    }
    fn details(sequence: &MultiTapSequence) -> MultiTapDetails {
        let positions: Vec<_> = sequence
            .contacts
            .values()
            .map(|contact| contact.initial)
            .collect();
        // Normalize before summing: finite contact positions must not overflow
        // while computing their center, including contacts at opposite extremes.
        let mean = |axis: fn(&Offset<f64>) -> f64| {
            let sum = positions.iter().map(axis).sum::<f64>();
            if sum.is_finite() {
                return sum / positions.len() as f64;
            }
            let scale = positions.iter().map(axis).map(f64::abs).fold(0.0, f64::max);
            if scale == 0.0 {
                return 0.0;
            }
            let normalized = positions
                .iter()
                .map(|position| axis(position) / scale)
                .sum::<f64>()
                / positions.len() as f64;
            normalized.clamp(-1.0, 1.0) * scale
        };
        let center = Offset::new(mean(|position| position.dx), mean(|position| position.dy));
        MultiTapDetails {
            pointer_count: positions.len(),
            positions,
            center,
            kind: sequence.kind,
        }
    }
    fn retire_entries(
        &self,
        sequence: &MultiTapSequence,
        disposition: GestureDisposition,
        first: &mut FirstPanic,
    ) {
        for contact in sequence.contacts.values() {
            keep_first(
                first,
                caught(|| {
                    if disposition.is_accepted() {
                        contact.entry.ask();
                    } else {
                        withdraw_cancelled(&contact.entry, self.membership.arena());
                    }
                }),
                "multi tap arena completion",
            );
            keep_first(
                first,
                caught(|| contact.entry.release()),
                "multi tap hold release",
            );
        }
    }
    /// Every contact lifted: ask for their contests, and announce the tap once it has won them
    /// all, which is now unless a member that decides first holds one open.
    fn complete(&self, sequence: MultiTapSequence) {
        let mut first = FirstPanic::new();
        self.completed.ask(
            sequence
                .contacts
                .values()
                .map(|contact| (contact.entry.clone(), contact.won))
                .collect(),
            Self::details(&sequence),
        );
        self.retire_entries(&sequence, GestureDisposition::Accepted, &mut first);
        let asked = sequence
            .contacts
            .values()
            .next()
            .and_then(|contact| self.completed.asked(contact.entry.contest()));
        if let Some(details) = asked {
            keep_first(
                &mut first,
                caught(|| self.announce(details)),
                "multi tap completion callback",
            );
        }
        finish_containment(first, std::thread::panicking());
    }

    fn announce(&self, details: MultiTapDetails) {
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_multi_tap.clone(), |callback| {
            callback(details);
        });
        notices.finish();
    }

    /// A completed tap will not be announced: one of its contests was lost, or the recognizer
    /// cancelled.
    fn drop_completed(&self, claim: Claim<MultiTapDetails>, end: ClaimEnd) {
        let mut first = FirstPanic::new();
        let details = claim.leave(end, self.membership.arena(), &mut first);
        self.notify_cancellation(details, first);
    }

    /// Tell the owner of a cancelled tap, then raise the first failure of its cancellation.
    fn notify_cancellation(&self, details: MultiTapDetails, mut first: FirstPanic) {
        let mut notices = CallbackSequence::new();
        notices.call(self.callbacks.on_multi_tap_cancel.clone(), |callback| {
            callback(details);
        });
        keep_first(
            &mut first,
            caught(|| notices.finish()),
            "multi tap cancellation callback",
        );
        finish_containment(first, std::thread::panicking());
    }

    /// End the contacts of a tap that is not complete, if there is one.
    fn cancel_sequence(&self) -> CancelOutcome {
        let Some(sequence) = self.sequence.borrow_mut().take() else {
            return CancelOutcome::Idle;
        };
        let details = Self::details(&sequence);
        self.deliver_cancellation(sequence, details);
        CancelOutcome::Cancelled
    }

    fn deliver_cancellation(&self, sequence: MultiTapSequence, details: MultiTapDetails) {
        if let Some(registration) = &sequence.deadline_registration {
            registration.withdraw();
        }
        let mut first = FirstPanic::new();
        self.retire_entries(&sequence, GestureDisposition::Rejected, &mut first);
        self.notify_cancellation(details, first);
    }
}
impl GestureRecognizer for MultiTapGestureRecognizer {
    fn allowed_devices(&self) -> PointerKindSet {
        self.allowed_devices
    }
    /// A Down with a finite position in both spaces.
    fn takes_down(&self, down: PointerDispatch<'_>) -> Option<super::recognizer::DownTake> {
        let finite = |position: Option<flui_foundation::geometry::Offset<f64>>| {
            position.is_some_and(|at| at.dx.is_finite() && at.dy.is_finite())
        };
        (matches!(down.local, PointerEvent::Down(_))
            && finite(down.local.position())
            && finite(down.global.position()))
        .then_some(super::recognizer::DownTake::Press)
    }
    fn add_pointer(&self, down: PointerDispatch<'_>) {
        if self.takes_down(down).is_none() {
            return;
        }
        let (PointerEvent::Down(data), Some(local), Some(global)) =
            (down.local, down.local.position(), down.global.position())
        else {
            return;
        };
        let pointer = data.pointer.id;
        let generation = self.last_id.get();
        let existing = self.sequence.borrow().as_ref().map(|sequence| {
            (
                sequence.id,
                sequence.deadline,
                sequence.contacts.len(),
                sequence.contacts.contains_key(&pointer),
            )
        });
        if let Some((_, _, _, true)) = existing {
            return;
        }
        if existing.is_some_and(|(_, _, count, _)| count >= self.required_pointer_count) {
            self.cancel_sequence();
            return;
        }
        let settings = self
            .settings
            .snapshot_for(super::recognizer::admission_kind(down.local));
        let now = self.membership.now();
        if self.last_id.get() != generation
            || self.sequence.borrow().as_ref().map(|sequence| sequence.id)
                != existing.map(|(id, _, _, _)| id)
        {
            return;
        }
        if existing
            .is_some_and(|(_, deadline, _, _)| deadline.is_some_and(|deadline| now >= deadline))
        {
            self.cancel_sequence();
            if self.last_id.get() == generation && self.sequence.borrow().is_none() {
                self.add_pointer(down);
            }
            return;
        }
        let Some(entry) = self.membership.join(pointer) else {
            return;
        };
        entry.hold();
        if self.last_id.get() != generation
            || self.sequence.borrow().as_ref().map(|sequence| sequence.id)
                != existing.map(|(id, _, _, _)| id)
        {
            entry.release_deferred();
            entry.withdraw_deferred();
            return;
        }
        let registration = if existing.is_none() {
            self.membership.register_deadline(pointer)
        } else {
            None
        };
        if existing.is_none() && registration.is_none() {
            entry.release_deferred();
            entry.withdraw_deferred();
            return;
        }
        let outgoing_registration = {
            let mut state = self.sequence.borrow_mut();
            if state.is_none() {
                let Some(id) = ContactId::next(&self.last_id) else {
                    drop(state);
                    entry.release_deferred();
                    entry.withdraw_deferred();
                    return;
                };
                *state = Some(MultiTapSequence {
                    id,
                    contacts: BTreeMap::new(),
                    kind: data.pointer.kind,
                    settings,
                    deadline: now.checked_add(Duration::from_millis(100)),
                    deadline_registration: registration,
                });
            }
            let sequence = state.as_mut().expect("BUG: multi tap sequence admitted");
            sequence.contacts.insert(
                pointer,
                PointerContact {
                    initial: local,
                    initial_global: global,
                    kind: data.pointer.kind,
                    down: true,
                    entry,
                    won: false,
                },
            );
            if sequence.contacts.len() == self.required_pointer_count {
                sequence.deadline = None;
                sequence.deadline_registration.take()
            } else {
                None
            }
        };
        drop(outgoing_registration);
        let publication = self.sequence.borrow().as_ref().and_then(|sequence| {
            sequence
                .deadline_registration
                .as_ref()
                .map(|registration| (registration.update_handle(), sequence.deadline))
        });
        if let Some((update, deadline)) = publication {
            let _ = update.publish(deadline);
        }
    }
    fn handle_event(&self, dispatch: PointerDispatch<'_>) {
        let Some(pointer) = dispatch.local.pointer_id() else {
            return;
        };
        match dispatch.local {
            PointerEvent::Move(_) => {
                let Some(position) = dispatch.local.position() else {
                    return;
                };
                let exceeded = {
                    let state = self.sequence.borrow();
                    let Some(sequence) = state.as_ref() else {
                        return;
                    };
                    let Some(contact) = sequence.contacts.get(&pointer) else {
                        return;
                    };
                    !position.dx.is_finite()
                        || !position.dy.is_finite()
                        || measured_travel(dispatch, contact.initial, contact.initial_global)
                            .any(|travel| sequence.settings.exceeds_hit_slop(contact.kind, travel))
                };
                if exceeded {
                    self.cancel_sequence();
                }
            }
            PointerEvent::Up(_) => {
                let (completed, apart) = {
                    let mut state = self.sequence.borrow_mut();
                    let Some(sequence) = state.as_mut() else {
                        return;
                    };
                    let Some(contact) = sequence.contacts.get_mut(&pointer) else {
                        return;
                    };
                    contact.down = false;
                    if sequence.contacts.len() < self.required_pointer_count {
                        // A contact lifted before the group was complete: the
                        // fingers were never all down together.
                        (None, true)
                    } else if sequence.contacts.values().all(|contact| !contact.down) {
                        (state.take(), false)
                    } else {
                        (None, false)
                    }
                };
                if let Some(sequence) = completed {
                    self.complete(sequence);
                } else if apart {
                    self.cancel_sequence();
                }
            }
            PointerEvent::Cancel(_) => {
                let tracks = self
                    .sequence
                    .borrow()
                    .as_ref()
                    .is_some_and(|sequence| sequence.contacts.contains_key(&pointer));
                if tracks {
                    self.cancel_sequence();
                }
            }
            _ => {}
        }
    }
    fn cancel(&self) -> CancelOutcome {
        let mut outcome = CancelOutcome::Idle;
        let mut first = caught(|| outcome = self.cancel_sequence());
        for claim in self.completed.take() {
            outcome = CancelOutcome::Cancelled;
            keep_first(
                &mut first,
                caught(|| self.drop_completed(claim, ClaimEnd::Cancelled)),
                "completed multi tap cancellation",
            );
        }
        finish_containment(first, std::thread::panicking());
        outcome
    }
}
impl GestureArenaMember for MultiTapGestureRecognizer {
    fn accept_gesture(&self, contest: GestureContest) {
        if let Some(contact) = self
            .sequence
            .borrow_mut()
            .as_mut()
            .and_then(|sequence| sequence.contacts.get_mut(&contest.pointer()))
        {
            contact.won |= contact.entry.contest() == contest;
        }
        if let Some(details) = self.completed.won(contest) {
            self.announce(details);
        }
    }
    fn reject_gesture(&self, contest: GestureContest) {
        if let Some(claim) = self.completed.lost(contest) {
            self.drop_completed(claim, ClaimEnd::Lost);
            return;
        }
        let tracks = self.sequence.borrow().as_ref().is_some_and(|sequence| {
            sequence
                .contacts
                .get(&contest.pointer())
                .is_some_and(|contact| contact.entry.contest() == contest)
        });
        if tracks {
            self.cancel_sequence();
        }
    }
    fn deadline(&self) -> Option<EventTime> {
        self.sequence
            .borrow()
            .as_ref()
            .and_then(|sequence| sequence.deadline)
    }
    fn poll_deadline(&self, now: EventTime) {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            self.cancel_sequence();
        }
    }
    fn poll_deadline_with_recovery(
        &self,
        now: EventTime,
        recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
    ) -> bool {
        use flui_foundation::panic::FailureClass;
        let arena = self.membership.arena();
        let mut prepared = None;
        let completed = arena.invoke_with_recovery(FailureClass::Unknown, recovery, |_| {
            let mut state = self.sequence.borrow_mut();
            if state
                .as_ref()
                .is_some_and(|sequence| sequence.deadline.is_some_and(|due| due <= now))
            {
                let sequence = state.take().expect("BUG: due multi-tap sequence exists");
                let details = Self::details(&sequence);
                prepared = Some((sequence, details));
            }
        });
        if !completed {
            return false;
        }
        if let Some((sequence, details)) = prepared {
            if let Some(registration) = &sequence.deadline_registration {
                registration.withdraw();
            }
            for contact in sequence.contacts.values() {
                arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                    withdraw_cancelled_with_recovery(&contact.entry, arena, scope);
                });
                arena.invoke_with_recovery(FailureClass::Unknown, recovery, |scope| {
                    contact.entry.release_with_recovery(scope);
                });
            }
            arena.invoke_with_recovery(FailureClass::Delivery, recovery, |_| {
                let mut notices = CallbackSequence::new();
                notices.call(self.callbacks.on_multi_tap_cancel.clone(), |callback| {
                    callback(details);
                });
                notices.finish();
            });
        }
        true
    }
}
impl Drop for MultiTapGestureRecognizer {
    fn drop(&mut self) {
        if let Some(sequence) = self.sequence.get_mut().take() {
            for contact in sequence.contacts.values() {
                contact.entry.release_deferred();
                contact.entry.withdraw_deferred();
            }
        }
    }
}
impl std::fmt::Debug for MultiTapGestureRecognizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiTapGestureRecognizer")
            .field("required_pointer_count", &self.required_pointer_count)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for MultiTapGestureRecognizerBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiTapGestureRecognizerBuilder")
            .field("required_pointer_count", &self.required_pointer_count)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}
