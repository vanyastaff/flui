//! The set of receivers one drag has entered, and the rules that keep their
//! enter, leave and drop honest (ADR-0211 §5, §8).
//!
//! Receivers are user code and may reenter the session that drives them, so no
//! borrow of the tracker is held across a call to one. State is committed first,
//! calls follow from owned clones, and a receiver whose `drag_entered` call was
//! still running when the tracker ended is sent its `drag_left` by the call that
//! entered it.
//!
//! A receiver is one registration: the lane ticket its node carries, holding
//! that receiver. A ticket its widget unregistered, or whose payload now holds
//! another receiver, no longer names it: the tracker leaves it at the next
//! move or tick and never drops on it.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use flui_platform::EventTime;
use flui_platform::transfer::data::{DropConclusion, DropFeedback, TransferActions};

use super::receiver::{
    Autoscroll, DragPoint, DropReceiver, ResolvedReceiver, SpringLoading, still_registered,
};
use super::requests::{OwnerWake, Requests};
use super::view::DragView;
use crate::close::ClosePanic;
use crate::pointer::{InteractionDispatchHandle, LocalPayloadTarget};

/// How often an autoscroll that no frame drives asks for a turn: one frame at
/// 60 Hz. Frames tick sooner on faster displays.
const AUTOSCROLL_FRAME: Duration = Duration::from_nanos(16_666_667);

/// What the receivers of one drag asked it for, over every hover of it. Cloning shares the record.
#[derive(Clone, Default)]
pub(crate) struct DragRecord {
    /// The requests, by which the drop is judged.
    pub(crate) requests: Arc<Requests>,
    /// The last receiver entered under each ticket, by which one that replaced another under its
    /// ticket is known. Kept as long as the requests, which name a receiver by its ticket.
    met: Rc<RefCell<Vec<Met>>>,
}

/// A receiver a drag entered and the ticket it was under.
type Met = (LocalPayloadTarget, Weak<dyn DropReceiver>);

impl DragRecord {
    /// The record of a drag whose requests may end while the owner's loop sleeps.
    pub(crate) fn waking(wake: OwnerWake) -> Self {
        Self {
            requests: Requests::waking(wake),
            met: Rc::default(),
        }
    }

    /// The drag enters `receiver` under `key`: it does not answer for one it replaced there.
    fn meets(&self, key: &LocalPayloadTarget, receiver: &Rc<dyn DropReceiver>) {
        let receiver = Rc::downgrade(receiver);
        let mut met = self.met.borrow_mut();
        match met.iter_mut().find(|(ticket, _)| ticket == key) {
            Some((_, last)) => {
                if !Weak::ptr_eq(&std::mem::replace(last, receiver.clone()), &receiver) {
                    self.requests.replaced(key.id());
                }
            }
            None => met.push((key.clone(), receiver)),
        }
    }
}

/// The receivers one hover of a drag is over. Cloning shares the state.
#[derive(Clone, Default)]
pub(crate) struct DropTracker {
    state: Rc<RefCell<TrackerState>>,
    record: DragRecord,
}

#[derive(Default)]
struct TrackerState {
    /// Innermost first, as of the last move.
    entered: Vec<Entered>,
    /// The receiver that accepted the last move, and the action it answered.
    accepting: Option<Accepting>,
    /// Autoscroll frames are due: the drag moved, or a receiver still scrolls.
    autoscroll: Option<AutoscrollClock>,
    /// Bumped by every move, so an autoscroll pass a move reentered keeps the
    /// frames that move asked for.
    moves: u64,
    /// The receiver that accepted the last move went away and the owner has not yet told the OS
    /// (or the in-window session) that nothing accepts: the number of the last debt, kept until the
    /// owner passes that debt or a newer one on, so a failure telling it is retried, whatever else
    /// clears the acceptance, and a call that returns late never clears a debt it did not see.
    owed_withdrawal: Option<OwedWithdrawal>,
    /// How many acceptances this drag has lost, so each debt has its own number.
    withdrawals: u64,
    ended: bool,
    /// The drop has a receiver, which has it or is about to: how the drag ends is the drop's to say.
    dropping: bool,
}

/// One withdrawal a tracker owes, numbered in the order its drag lost acceptances, so passing an
/// older one on leaves a newer one owed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct OwedWithdrawal(u64);

impl TrackerState {
    fn owe_withdrawal(&mut self) {
        self.withdrawals = self
            .withdrawals
            .checked_add(1)
            .expect("BUG: one drag loses fewer than 2^64 acceptances");
        self.owed_withdrawal = Some(OwedWithdrawal(self.withdrawals));
    }
}

/// How far a receiver's enter has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrival {
    /// `drag_entered` has not been called.
    Due,
    /// `drag_entered` is running.
    Entering,
    /// `drag_entered` has returned.
    Announced,
}

struct Entered {
    key: LocalPayloadTarget,
    receiver: Rc<dyn DropReceiver>,
    lane: InteractionDispatchHandle,
    /// How far the receiver's enter has come. Until it has returned a leave is owed by the call that
    /// is entering it, not by whoever removes the entry.
    arrival: Arrival,
    point: DragPoint,
    spring: Option<Spring>,
}

impl Entered {
    /// `drag_entered` has returned.
    fn is_announced(&self) -> bool {
        self.arrival == Arrival::Announced
    }

    fn is(&self, key: &LocalPayloadTarget, receiver: &Rc<dyn DropReceiver>) -> bool {
        self.key == *key && Rc::ptr_eq(&self.receiver, receiver)
    }

    fn is_registered(&self) -> bool {
        still_registered(&self.lane, &self.key, &self.receiver)
    }
}

#[derive(Clone, Copy)]
struct Spring {
    delay: Duration,
    since: Option<EventTime>,
    fired: bool,
}

#[derive(Clone, Copy)]
struct AutoscrollClock {
    /// When the previous frame ran, or the hover began; `None` until a time
    /// is known.
    since: Option<EventTime>,
    /// The last frame scrolled, so the next one is due a frame later. The
    /// first frame after a move rides the frame that move requests.
    scrolling: bool,
}

#[derive(Clone)]
struct Accepting {
    key: LocalPayloadTarget,
    receiver: Rc<dyn DropReceiver>,
    action: TransferActions,
    /// Full bitmask of actions (`answer.accept & view.allowed()`) the receiver
    /// agreed to accept, validated when the OS delivers `Dropped` (ADR-0211 §16).
    accepted_mask: TransferActions,
}

/// What a finished tracker did with a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// A receiver took the drop.
    Delivered,
    /// No receiver had accepted the last move, or the drop carried no action.
    NoRecipient,
}

/// What a tick changed that the drag's owner must pass on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ticked {
    /// A receiver scrolled its content under the drag: what is under the
    /// pointer may have changed though the pointer did not move.
    pub(crate) scrolled: bool,
}

/// A receiver a move has still to call.
struct Step {
    receiver: Rc<dyn DropReceiver>,
    key: LocalPayloadTarget,
    lane: InteractionDispatchHandle,
    point: DragPoint,
}

/// The single action a hover answer names: when a target answers several the
/// platform convention order picks one (copy, then move, then link).
pub(crate) fn single_action(actions: TransferActions) -> Option<TransferActions> {
    [
        TransferActions::COPY,
        TransferActions::MOVE,
        TransferActions::LINK,
    ]
    .into_iter()
    .find(|action| actions.contains(*action))
}

impl DropTracker {
    /// A tracker of one of the hovers `record` is of.
    pub(crate) fn new(record: DragRecord) -> Self {
        Self {
            state: Rc::default(),
            record,
        }
    }

    /// The drag dropped on this hover, whose receivers are about to hear so.
    pub(crate) fn drop_begins(&self) {
        self.record.requests.drop_begins();
    }

    /// How the drop ended ([`Requests::conclusion`]).
    pub(crate) fn conclusion(&self) -> Option<DropConclusion> {
        self.record.requests.conclusion()
    }

    /// `view` for the receiver registered under `key`, whose requests are logged as its own.
    fn seen_by<'b>(&'b self, view: &DragView<'b>, key: &LocalPayloadTarget) -> DragView<'b> {
        view.asked_by(&self.record.requests, key.id())
    }

    /// Whether the tracker has finished: no further update has any effect.
    pub(crate) fn is_ended(&self) -> bool {
        self.state.borrow().ended
    }

    /// Whether a receiver is taking the drop: the drag can no longer be cancelled.
    pub(crate) fn is_dropping(&self) -> bool {
        self.state.borrow().dropping
    }

    /// Whether the drag is over a receiver whose enter has been announced,
    /// accepting or not.
    pub(crate) fn is_over_receiver(&self) -> bool {
        self.state
            .borrow()
            .entered
            .iter()
            .any(|entered| entered.is_announced())
    }

    /// Move the drag to `hits` (innermost first) at `global`. Receivers no longer
    /// under the pointer get their one leave, new ones their enter, the rest a
    /// move. Returns the action the innermost accepting receiver answered, which
    /// the drop would take, or `None` when nothing accepts.
    pub(crate) fn update(
        &self,
        hits: Vec<ResolvedReceiver>,
        view: &DragView<'_>,
        global: flui_foundation::geometry::Offset<f64>,
        time: Option<EventTime>,
    ) -> Option<TransferActions> {
        let mut failure = ClosePanic::new();
        let mut leaving = Vec::new();
        let mut steps = Vec::new();
        let this_move;
        {
            let mut state = self.state.borrow_mut();
            if state.ended {
                return None;
            }
            let mut previous = std::mem::take(&mut state.entered);
            let mut current = Vec::with_capacity(hits.len());
            for hit in &hits {
                let point = DragPoint {
                    global,
                    local: hit.local,
                    time,
                };
                let known = previous
                    .iter()
                    .position(|entered| hit.is_same(&entered.key, &entered.receiver));
                current.push(match known {
                    Some(index) => Entered {
                        point,
                        ..previous.swap_remove(index)
                    },
                    None => Entered {
                        key: hit.key.clone(),
                        receiver: Rc::clone(&hit.receiver),
                        lane: hit.lane.clone(),
                        arrival: Arrival::Due,
                        point,
                        spring: None,
                    },
                });
                steps.push(Step {
                    receiver: Rc::clone(&hit.receiver),
                    key: hit.key.clone(),
                    lane: hit.lane.clone(),
                    point,
                });
            }
            leaving.extend(
                previous
                    .into_iter()
                    .filter(|entered| entered.is_announced())
                    .map(|entered| (entered.key, entered.receiver)),
            );
            state.entered = current;
            state.moves = state
                .moves
                .checked_add(1)
                .expect("BUG: fewer than 2^64 moves per drag");
            this_move = state.moves;
            if state.entered.is_empty() {
                state.autoscroll = None;
            } else {
                // A move keeps the clock of frames already running, so a drag
                // moving every frame does not lose the time between them.
                let clock = state.autoscroll.get_or_insert(AutoscrollClock {
                    since: time,
                    scrolling: false,
                });
                if clock.since.is_none() {
                    clock.since = time;
                }
            }
        }
        for (key, receiver) in leaving {
            failure.invoke(|| receiver.drag_left(&self.seen_by(view, &key)));
        }
        let mut answers: Vec<(
            LocalPayloadTarget,
            Rc<dyn DropReceiver>,
            InteractionDispatchHandle,
            DropFeedback,
        )> = Vec::new();
        for Step {
            receiver,
            key,
            lane,
            point,
        } in steps
        {
            let answer = match self.reach(this_move, &key, &receiver) {
                None => continue,
                Some(Arrival::Entering | Arrival::Announced) => {
                    failure.invoke(|| receiver.drag_moved(&self.seen_by(view, &key), point))
                }
                Some(Arrival::Due) => {
                    self.record.meets(&key, &receiver);
                    let answer =
                        failure.invoke(|| receiver.drag_entered(&self.seen_by(view, &key), point));
                    let spring = failure.invoke(|| receiver.spring_loading()).flatten();
                    let removed = {
                        let mut state = self.state.borrow_mut();
                        match state.entered.iter_mut().find(|e| e.is(&key, &receiver)) {
                            Some(entered) => {
                                entered.arrival = Arrival::Announced;
                                entered.spring = spring.map(|SpringLoading { delay }| Spring {
                                    delay,
                                    since: point.time,
                                    fired: false,
                                });
                                false
                            }
                            None => true,
                        }
                    };
                    if removed {
                        // Removed while its enter ran: the remover left it
                        // unannounced, so the leave is owed here.
                        failure.invoke(|| receiver.drag_left(&self.seen_by(view, &key)));
                        continue;
                    }
                    answer
                }
            };
            if let Some(answer) = answer {
                answers.push((key, receiver, lane, answer));
            }
        }
        let mut accepted = None;
        for (key, receiver, lane, answer) in answers {
            if accepted.is_none()
                && still_registered(&lane, &key, &receiver)
                && let Some(accepted_mask) = answer.accept.map(|accept| accept & view.allowed())
                && let Some(action) = single_action(accepted_mask)
            {
                accepted = Some(Accepting {
                    key,
                    receiver,
                    action,
                    accepted_mask,
                });
            } else {
                failure.retire(receiver);
            }
        }
        let (action, retired_old, retired_new) = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                (None, None, accepted)
            } else if state.moves == this_move {
                let is_entered = accepted.as_ref().is_some_and(|cand| {
                    state
                        .entered
                        .iter()
                        .any(|entered| entered.is(&cand.key, &cand.receiver))
                });
                let (next, rejected) = if is_entered {
                    (accepted, None)
                } else {
                    (None, accepted)
                };
                let old = std::mem::replace(&mut state.accepting, next);
                let act = state.accepting.as_ref().map(|accepting| accepting.action);
                (act, old, rejected)
            } else {
                let act = state.accepting.as_ref().map(|accepting| accepting.action);
                (act, None, accepted)
            }
        };
        failure.retire(retired_old);
        failure.retire(retired_new);
        failure.retire(hits);
        failure.finish();
        action
    }

    /// How far the enter of `receiver` has come, now that `this_move` is about to call it; one that
    /// was due starts. `None` when the move has nothing more to say to it: the drag ended, a
    /// callback moved it on, and that newer move called every receiver it is over, or the receiver
    /// went.
    fn reach(
        &self,
        this_move: u64,
        key: &LocalPayloadTarget,
        receiver: &Rc<dyn DropReceiver>,
    ) -> Option<Arrival> {
        let mut state = self.state.borrow_mut();
        if state.ended || state.moves != this_move {
            return None;
        }
        let entered = state.entered.iter_mut().find(|e| e.is(key, receiver))?;
        let arrival = entered.arrival;
        if arrival == Arrival::Due {
            entered.arrival = Arrival::Entering;
        }
        Some(arrival)
    }

    /// End the drag. With `drop` naming the action the drop resolved to, the
    /// receiver that accepted the last move takes it, if it is still
    /// registered; every other receiver that was entered, a declined one
    /// included, gets its one leave. Idempotent.
    pub(crate) fn finish(&self, view: &DragView<'_>, drop: Option<TransferActions>) -> Dropped {
        let mut failure = ClosePanic::new();
        let (recipient, others) = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                if drop.is_some() {
                    self.record.requests.drop_unmet();
                }
                return Dropped::NoRecipient;
            }
            state.ended = true;
            state.autoscroll = None;
            let accepting = state.accepting.take();
            let mut entered = std::mem::take(&mut state.entered);
            let recipient = match (drop, accepting) {
                (Some(action), Some(accepting))
                    if !action.is_empty() && accepting.accepted_mask.contains(action) =>
                {
                    entered
                        .iter()
                        .position(|e| {
                            e.is(&accepting.key, &accepting.receiver)
                                && e.is_announced()
                                && e.is_registered()
                        })
                        .map(|index| (entered.remove(index), action))
                }
                _ => None,
            };
            state.dropping = recipient.is_some();
            (recipient, entered)
        };
        for other in others {
            if other.is_announced() {
                failure.invoke(|| other.receiver.drag_left(&self.seen_by(view, &other.key)));
            }
        }
        let mut dropped = Dropped::NoRecipient;
        if let Some((entered, action)) = recipient {
            self.record.requests.drop_reaches(entered.key.id());
            let taken = failure.invoke(|| {
                let view = self.seen_by(view, &entered.key);
                entered.receiver.dropped(&view, entered.point, action);
            });
            self.record.requests.drop_told(taken.is_none());
            dropped = Dropped::Delivered;
        } else if drop.is_some() {
            self.record.requests.drop_unmet();
        }
        failure.finish();
        dropped
    }

    /// Advance the hover to `now`: receivers whose registration went away
    /// leave, the spring-loading of every receiver hovered past its delay
    /// runs once per hover, and one autoscroll frame runs.
    pub(crate) fn tick(&self, view: &DragView<'_>, now: EventTime) -> Ticked {
        let mut failure = ClosePanic::new();
        self.leave_unregistered(view, &mut failure);
        self.spring_load(view, now, &mut failure);
        let scrolled = self.autoscroll_frame(view, now, &mut failure);
        failure.finish();
        Ticked { scrolled }
    }

    /// Whether `hits` names the exact same entered receivers at the same local
    /// positions as the last move, so a resting-pointer recheck after a repaint
    /// does not trigger redundant `drag_moved` callbacks or frame loops.
    pub(crate) fn matches_entered(&self, hits: &[ResolvedReceiver]) -> bool {
        let state = self.state.borrow();
        if state.ended || state.entered.len() != hits.len() {
            return false;
        }
        state.entered.iter().zip(hits.iter()).all(|(entered, hit)| {
            entered.is(&hit.key, &hit.receiver)
                && entered.point.local == hit.local
                && entered.is_registered()
        })
    }

    /// Forget the receiver that accepted the last move once its ticket no longer holds it, so no
    /// drop goes to it, and owe its withdrawal (`owed_withdrawal`). No receiver runs: the ones
    /// that went leave at the next [`tick`](Self::tick).
    pub(crate) fn forget_unregistered_acceptance(&self) {
        let mut state = self.state.borrow_mut();
        if state.ended {
            return;
        }
        let gone = state.accepting.as_ref().is_some_and(|accepting| {
            !state.entered.iter().any(|entered| {
                entered.is(&accepting.key, &accepting.receiver) && entered.is_registered()
            })
        });
        if gone {
            state.accepting = None;
            state.owe_withdrawal();
        }
    }

    /// The withdrawal owed since the receiver that accepted the last move went away, until the
    /// owner passes it on ([`withdrawal_passed_on`](Self::withdrawal_passed_on)).
    pub(crate) fn owed_withdrawal(&self) -> Option<OwedWithdrawal> {
        let state = self.state.borrow();
        if state.ended {
            return None;
        }
        state.owed_withdrawal
    }

    /// The owner told the OS, or the in-window session, an answer that replaces `owed` and every
    /// older debt. A debt owed after `owed` was read stays owed.
    pub(crate) fn withdrawal_passed_on(&self, owed: OwedWithdrawal) {
        let mut state = self.state.borrow_mut();
        if state.owed_withdrawal.is_some_and(|current| current <= owed) {
            state.owed_withdrawal = None;
        }
    }

    /// Leave every entered receiver whose ticket no longer holds it; when the one that accepted the
    /// last move was among them, its withdrawal is owed.
    fn leave_unregistered(&self, view: &DragView<'_>, failure: &mut ClosePanic) {
        let gone = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                return;
            }
            let (kept, gone): (Vec<Entered>, Vec<Entered>) = std::mem::take(&mut state.entered)
                .into_iter()
                .partition(Entered::is_registered);
            state.entered = kept;
            let lost = state.accepting.as_ref().is_some_and(|accepting| {
                gone.iter()
                    .any(|entered| entered.is(&accepting.key, &accepting.receiver))
            });
            if lost {
                state.accepting = None;
                state.owe_withdrawal();
            }
            gone
        };
        for entered in gone {
            if entered.is_announced() && !self.is_ended() {
                failure.invoke(|| {
                    entered
                        .receiver
                        .drag_left(&self.seen_by(view, &entered.key));
                });
            }
        }
    }

    fn spring_load(&self, view: &DragView<'_>, now: EventTime, failure: &mut ClosePanic) {
        let due: Vec<(LocalPayloadTarget, Rc<dyn DropReceiver>)> = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                return;
            }
            state
                .entered
                .iter_mut()
                .filter_map(|entered| {
                    let spring = entered.spring.as_mut()?;
                    let since = *spring.since.get_or_insert(now);
                    if spring.fired || now.saturating_duration_since(since) < spring.delay {
                        return None;
                    }
                    spring.fired = true;
                    Some((entered.key.clone(), Rc::clone(&entered.receiver)))
                })
                .collect()
        };
        for (key, receiver) in due {
            if self.is_ended() {
                break;
            }
            failure.invoke(|| receiver.spring_loaded(&self.seen_by(view, &key)));
        }
    }

    /// Ask the receivers under the drag, innermost first, for one autoscroll
    /// frame, until one scrolls. When none does, frames stop until the next
    /// move. Returns whether one scrolled.
    fn autoscroll_frame(
        &self,
        view: &DragView<'_>,
        now: EventTime,
        failure: &mut ClosePanic,
    ) -> bool {
        let (elapsed, moves, candidates) = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                return false;
            }
            let Some(clock) = state.autoscroll.as_mut() else {
                return false;
            };
            let elapsed = clock
                .since
                .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
            clock.since = Some(now);
            let candidates: Vec<(LocalPayloadTarget, Rc<dyn DropReceiver>, DragPoint)> = state
                .entered
                .iter()
                .filter(|entered| entered.is_announced())
                .map(|entered| {
                    (
                        entered.key.clone(),
                        Rc::clone(&entered.receiver),
                        entered.point,
                    )
                })
                .collect();
            (elapsed, state.moves, candidates)
        };
        let mut scrolling = false;
        for (key, receiver, point) in candidates {
            if self.is_ended() {
                return false;
            }
            // A receiver that panicked scrolls nothing; the next one out is asked.
            if failure.invoke(|| receiver.autoscroll(&self.seen_by(view, &key), point, elapsed))
                == Some(Autoscroll::Scrolling)
            {
                scrolling = true;
                break;
            }
        }
        let mut state = self.state.borrow_mut();
        if scrolling {
            if let Some(clock) = state.autoscroll.as_mut() {
                clock.scrolling = true;
            }
        } else if state.moves == moves {
            state.autoscroll = None;
        }
        scrolling
    }

    /// When the tracker next has work: at once while a withdrawal is owed, else the earliest
    /// pending spring-loading or
    /// autoscroll frame. A hover that carries no time yet asks for a turn at
    /// once, which stamps it.
    pub(crate) fn next_deadline(&self) -> Option<EventTime> {
        let state = self.state.borrow();
        if state.ended {
            return None;
        }
        let at_once = EventTime::from_nanos(0);
        // A withdrawal a failure left owed is told again at the next turn, not at an unrelated
        // wake, before the OS resolves a drop from the answer it still holds.
        if state.owed_withdrawal.is_some() {
            return Some(at_once);
        }
        let springs = state.entered.iter().filter_map(|entered| {
            let spring = entered.spring.as_ref()?;
            if spring.fired {
                return None;
            }
            Some(
                spring
                    .since
                    .map_or(Some(at_once), |since| since.checked_add(spring.delay)),
            )
        });
        let frame = state
            .autoscroll
            .filter(|clock| clock.scrolling)
            .map(|clock| {
                clock
                    .since
                    .map_or(Some(at_once), |since| since.checked_add(AUTOSCROLL_FRAME))
            });
        springs.chain(frame).flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drag::receiver::DropReceiverSlot;
    use crate::drag::view::DragScope;
    use crate::events::PointerKind;
    use crate::pointer::InteractionLane;
    use flui_foundation::geometry::Offset;

    struct ReentrantDecliningReceiver {
        tracker: DropTracker,
        hit_slot: RefCell<Option<ResolvedReceiver>>,
        reentered: std::cell::Cell<bool>,
    }

    impl DropReceiver for ReentrantDecliningReceiver {
        fn drag_entered(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
            DropFeedback {
                accept: Some(TransferActions::COPY),
            }
        }

        fn drag_moved(&self, view: &DragView<'_>, _: DragPoint) -> DropFeedback {
            if self.reentered.replace(true) {
                // Newer inner move: decline!
                DropFeedback { accept: None }
            } else {
                // Outer move: re-entrantly deliver a newer move over this same receiver where it
                // declines (`accept: None`), then return `COPY` from the stale outer move!
                let hit = self.hit_slot.borrow().clone().expect("hit");
                let inner = self
                    .tracker
                    .update(vec![hit], view, Offset::new(18.0, 18.0), None);
                assert_eq!(inner, None);
                DropFeedback {
                    accept: Some(TransferActions::COPY),
                }
            }
        }

        fn drag_left(&self, _: &DragView<'_>) {}

        fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {}
    }

    #[test]
    fn reentrant_move_inside_callback_is_not_overwritten_by_outer_update() {
        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = DropTracker::default();
        let receiver_concrete = Rc::new(ReentrantDecliningReceiver {
            tracker: tracker.clone(),
            hit_slot: RefCell::new(None),
            reentered: std::cell::Cell::new(false),
        });
        let receiver: Rc<dyn DropReceiver> = receiver_concrete.clone();
        let view = DragView {
            data: None,
            offer: None,
            key: None,
            scope: DragScope::External,
            allowed: TransferActions::COPY,
            source: None,
            asker: None,
            pointer: PointerKind::Mouse,
        };

        lane.enter(|| {
            let key = handle
                .register_local_payload(Rc::new(DropReceiverSlot(Rc::clone(&receiver))))
                .expect("register receiver");
            let hit = || ResolvedReceiver {
                key: key.clone(),
                receiver: Rc::clone(&receiver),
                lane: handle.clone(),
                local: Offset::new(10.0, 10.0),
            };
            *receiver_concrete.hit_slot.borrow_mut() = Some(hit());
            assert_eq!(
                tracker.update(vec![hit()], &view, Offset::new(10.0, 10.0), None),
                Some(TransferActions::COPY)
            );
            // Second move triggers `drag_moved`, which re-entrantly declines on a newer move.
            let _ = tracker.update(vec![hit()], &view, Offset::new(12.0, 12.0), None);
            // Finishing with COPY now must deliver to NO recipient because the newer
            // inner move declined!
            assert_eq!(
                tracker.finish(&view, Some(TransferActions::COPY)),
                Dropped::NoRecipient,
                "outer DropTracker::update must not overwrite state.accepting from a newer re-entrant move"
            );

            // Also verify a target that unregisters itself inside `drag_moved` while returning
            // `COPY` is filtered out by `still_registered` rather than accepted!
            struct SelfUnregisteringReceiver {
                handle: InteractionDispatchHandle,
                key_slot: RefCell<Option<LocalPayloadTarget>>,
            }
            impl DropReceiver for SelfUnregisteringReceiver {
                fn drag_entered(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
                    if let Some(key) = self.key_slot.borrow().as_ref() {
                        self.handle
                            .unregister_local_payload(key.clone())
                            .expect("unregister");
                    }
                    DropFeedback {
                        accept: Some(TransferActions::COPY),
                    }
                }
                fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
                    DropFeedback {
                        accept: Some(TransferActions::COPY),
                    }
                }
                fn drag_left(&self, _: &DragView<'_>) {}
                fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {}
            }
            let tracker2 = DropTracker::default();
            let unregistering = Rc::new(SelfUnregisteringReceiver {
                handle: handle.clone(),
                key_slot: RefCell::new(None),
            });
            let receiver2: Rc<dyn DropReceiver> = unregistering.clone();
            let key2 = handle
                .register_local_payload(Rc::new(DropReceiverSlot(Rc::clone(&receiver2))))
                .expect("register receiver 2");
            *unregistering.key_slot.borrow_mut() = Some(key2.clone());
            let hit2 = ResolvedReceiver {
                key: key2,
                receiver: receiver2,
                lane: handle.clone(),
                local: Offset::new(5.0, 5.0),
            };
            assert_eq!(
                tracker2.update(vec![hit2], &view, Offset::new(5.0, 5.0), None),
                None,
                "a receiver that unregisters during its callback must not become accepting"
            );
            assert_eq!(
                tracker2.finish(&view, Some(TransferActions::COPY)),
                Dropped::NoRecipient
            );
        });
    }

    /// `DropTracker::finish` validates the OS-resolved drop action against the
    /// accepting receiver's accepted mask (ADR-0211 §16): an action the
    /// receiver never accepted delivers `drag_left` and never calls `dropped`.
    #[test]
    fn finish_refuses_action_not_accepted_by_receiver() {
        struct CopyOnlyReceiver {
            dropped: std::cell::Cell<bool>,
            left: std::cell::Cell<bool>,
        }
        impl DropReceiver for CopyOnlyReceiver {
            fn drag_entered(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
                DropFeedback {
                    accept: Some(TransferActions::COPY),
                }
            }
            fn drag_moved(&self, _: &DragView<'_>, _: DragPoint) -> DropFeedback {
                DropFeedback {
                    accept: Some(TransferActions::COPY),
                }
            }
            fn drag_left(&self, _: &DragView<'_>) {
                self.left.set(true);
            }
            fn dropped(&self, _: &DragView<'_>, _: DragPoint, _: TransferActions) {
                self.dropped.set(true);
            }
        }

        let lane = InteractionLane::try_new().expect("lane");
        let handle = lane.dispatch_handle();
        let tracker = DropTracker::default();
        let concrete = Rc::new(CopyOnlyReceiver {
            dropped: std::cell::Cell::new(false),
            left: std::cell::Cell::new(false),
        });
        let receiver: Rc<dyn DropReceiver> = concrete.clone();
        let view = DragView {
            data: None,
            offer: None,
            key: None,
            scope: DragScope::External,
            allowed: TransferActions::COPY | TransferActions::MOVE,
            source: None,
            asker: None,
            pointer: PointerKind::Mouse,
        };

        lane.enter(|| {
            let key = handle
                .register_local_payload(Rc::new(DropReceiverSlot(Rc::clone(&receiver))))
                .expect("register");
            let hit = ResolvedReceiver {
                key,
                receiver: Rc::clone(&receiver),
                lane: handle.clone(),
                local: Offset::new(4.0, 4.0),
            };
            assert_eq!(
                tracker.update(vec![hit], &view, Offset::new(4.0, 4.0), None),
                Some(TransferActions::COPY)
            );
            assert_eq!(
                tracker.finish(&view, Some(TransferActions::MOVE)),
                Dropped::NoRecipient,
                "receiver only accepted COPY, so MOVE must be rejected"
            );
            assert!(
                !concrete.dropped.get(),
                "dropped must not run on unaccepted action"
            );
            assert!(
                concrete.left.get(),
                "receiver must receive drag_left when drop is rejected"
            );
        });
    }
}
