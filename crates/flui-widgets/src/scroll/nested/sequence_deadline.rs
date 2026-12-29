//! What a wheel or trackpad sequence does without a further packet, on the
//! arena's event timeline: it ends at the binding's latch idle deadline
//! (ADR-0209 §5), and a leaf whose snap policy counts in steps settles once
//! the packets fall quiet (ADR-0544 §4).
//!
//! The binding latches a source's packets into one sequence and reports,
//! with each one, when that latch lapses
//! ([`GestureArena::dispatched_latch_end`]). The leaf that leads the
//! sequence arms one deadline of the arena's owner clock for that event
//! time, so the host wakes for it like a recognizer's, and the poll ends
//! the sequence there: exactly when the binding's latch lapses, so the
//! next packet's new latch is a new sequence for the channel too. A packet
//! before the deadline moves it on; a packet the binding marks as its
//! latch's last ends the sequence once it is dispatched.

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::panic::FirstPanic;
use flui_interaction::gesture::{
    GestureArena, GestureArenaMember, GestureContest, GestureDeadlineRegistration,
    GestureDeadlineUpdate, ScrollLatchEnd,
};
use flui_platform::EventTime;

use super::ScrollSequence;

/// How long after the last packet of a stream without phases a leaf whose
/// snap policy counts in steps settles on its item: long enough to keep the
/// slow end of a touchpad's stream in one piece.
const QUIET_SETTLE: Duration = Duration::from_millis(150);

/// What a deadline does to its sequence once it is due.
type Act = fn(&Rc<ScrollSequence>, &mut FirstPanic);

/// One armed deadline of a sequence. Dropping it withdraws the deadline.
pub(crate) struct SequenceDeadline {
    due: Rc<Due>,
    registration: GestureDeadlineRegistration,
    /// The arena the deadline is registered on.
    arena: GestureArena,
}

impl SequenceDeadline {
    /// Arm a deadline of `sequence` on `arena`'s owner clock that does `act`;
    /// `None` when the arena admits no deadline (closed, or identities
    /// exhausted), and the sequence then goes on until the next one, as
    /// without a deadline.
    pub(crate) fn arm(
        arena: &GestureArena,
        sequence: &Rc<ScrollSequence>,
        act: Act,
    ) -> Option<Self> {
        let due = Rc::new(Due {
            at: Cell::new(None),
            sequence: Rc::downgrade(sequence),
            act,
        });
        let member: Rc<dyn GestureArenaMember> = Rc::clone(&due) as Rc<dyn GestureArenaMember>;
        match arena.register_deadline(&member) {
            Ok(registration) => Some(Self {
                due,
                registration,
                arena: arena.clone(),
            }),
            Err(error) => {
                tracing::debug!(
                    %error,
                    "a wheel sequence has no deadline; it ends with the next sequence"
                );
                None
            }
        }
    }

    /// Whether the deadline is registered on `arena`. A presentation that
    /// swaps its gesture arena mid-sequence makes it stale: the old arena's
    /// owner clock is the one that would wake for it.
    pub(crate) fn is_on(&self, arena: &GestureArena) -> bool {
        self.arena.admits_like(arena)
    }

    /// The deadline is now at `at`, unless moved on again. The returned
    /// handle publishes the time; [`publish`](Self::publish) it once no
    /// borrow is held, since publishing wakes the host.
    pub(crate) fn move_to(&self, at: EventTime) -> GestureDeadlineUpdate {
        self.due.at.set(Some(at));
        self.registration.update_handle()
    }

    /// Publish `at` through `update`, from [`move_to`](Self::move_to).
    pub(crate) fn publish(update: &GestureDeadlineUpdate, at: EventTime) {
        if let Err(error) = update.publish(Some(at)) {
            tracing::debug!(%error, "a wheel sequence's deadline could not be published");
        }
    }
}

/// The deadline source: polled once its time is due.
struct Due {
    at: Cell<Option<EventTime>>,
    sequence: Weak<ScrollSequence>,
    act: Act,
}

impl GestureArenaMember for Due {
    // It joins no contest.
    fn accept_gesture(&self, _contest: GestureContest) {}

    fn reject_gesture(&self, _contest: GestureContest) {}

    fn deadline(&self) -> Option<EventTime> {
        self.at.get()
    }

    fn poll_deadline(&self, now: EventTime) {
        if self.at.get().is_none_or(|at| at > now) {
            return;
        }
        // Disarmed before anyone is told: a repeated poll acts once.
        self.at.set(None);
        let Some(sequence) = self.sequence.upgrade() else {
            return;
        };
        let mut failure = FirstPanic::new();
        (self.act)(&sequence, &mut failure);
        failure.resume();
    }
}

/// How the leaf of a wheel sequence comes to rest after a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WheelRest {
    /// Where the packet left it.
    WhereItIs,
    /// It settles through its snap policy once no packet came for
    /// [`QUIET_SETTLE`], or with the latch's end if that comes first: a
    /// stream without phases does not say where it ends.
    WhenQuiet,
    /// It settles through its snap policy when the latch ends: a phased
    /// stream says so.
    AtLatchEnd,
}

/// Follow the binding's report of where the latch of the packet just
/// dispatched ends, for `sequence`, the one its leaf leads for it, whose
/// leaf comes to rest as `rest` says; `None` changes nothing of that.
pub(super) fn follow_latch(
    sequence: &Rc<ScrollSequence>,
    arena: &GestureArena,
    end: ScrollLatchEnd,
    rest: Option<WheelRest>,
    failure: &mut FirstPanic,
) {
    if let Some(rest) = rest {
        sequence.owe_leaf_settle(rest != WheelRest::WhereItIs);
        if rest == WheelRest::WhenQuiet && !matches!(end, ScrollLatchEnd::WithThisPacket) {
            sequence.settle_leaf_at(arena, arena.now() + QUIET_SETTLE);
        } else {
            sequence.settle_leaf_with_latch();
        }
    }
    match end {
        ScrollLatchEnd::IdleAt(due) => sequence.lapse_at(arena, due),
        ScrollLatchEnd::WithThisPacket => sequence.lapse(failure),
        // A future kind of end the channel does not know waits for the
        // next sequence.
        _ => {}
    }
}
