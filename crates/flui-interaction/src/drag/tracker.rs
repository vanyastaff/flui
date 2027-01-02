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
use flui_platform::transfer::{DropConclusion, DropFeedback, TransferActions};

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
    fn enter_receiver(&self, key: &LocalPayloadTarget, receiver: &Rc<dyn DropReceiver>) {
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

impl DropTracker {
    /// Retire every entered and accepting receiver individually under `failure`
    /// so dropping the tracker cannot run two panicking receiver destructors
    /// inside one unwind (ADR-0281 §3).
    pub(crate) fn retire(&self, failure: &mut crate::close::ClosePanic) {
        let (entered_targets, accepting) = {
            let mut state = self.state.borrow_mut();
            state.ended = true;
            (
                std::mem::take(&mut state.entered_targets),
                state.accepting.take(),
            )
        };
        for entry in entered_targets {
            failure.retire(entry);
        }
        failure.retire(accepting);
    }
}

#[derive(Default)]
struct TrackerState {
    /// Innermost first, as of the last move.
    entered_targets: Vec<EnteredTarget>,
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
    /// Monotonic counter numbering each entered receiver instance so a re-entrant
    /// leave + re-enter cannot confuse two enter calls for the same receiver.
    next_enter_seq: u64,
    /// The allowed-action mask of the latest move, used when promoting a
    /// superseded `drag_entered` answer so permissions narrowed by a newer move
    /// are never exceeded.
    latest_allowed: TransferActions,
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
    /// `drag_entered` is running.
    Entering,
    /// `drag_entered` has returned.
    Announced,
}

struct EnteredTarget {
    key: LocalPayloadTarget,
    receiver: Rc<dyn DropReceiver>,
    lane: InteractionDispatchHandle,
    /// Monotonic identity of this enter instance.
    enter_seq: u64,
    /// How far the receiver's enter has come. Until it has returned a leave is owed by the call that
    /// is entering it, not by whoever removes the entry.
    arrival: Arrival,
    /// A re-entrant move left this receiver while its `drag_entered` was still
    /// on the call stack; kept in `state.entered` until `drag_entered` returns
    /// so a subsequent re-entrant move back onto it does not invoke a duplicate
    /// nested `drag_entered`.
    left_during_enter: bool,
    point: DragPoint,
    spring: Option<Spring>,
}

impl EnteredTarget {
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
    /// agreed to accept, validated when the OS delivers `DropDisposition` (ADR-0211 §16).
    accepted_mask: TransferActions,
}

/// What a finished tracker did with a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DropDisposition {
    /// A receiver took the drop.
    Delivered,
    /// No receiver had accepted the last move, or the drop carried no action.
    NoRecipient,
}

/// What a tick changed that the drag's owner must pass on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TickChanges {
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
    /// Returns `false` when the offer already dropped on another hover.
    pub(crate) fn drop_begins(&self) -> bool {
        self.record.requests.drop_begins()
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

    /// How many moves this tracker has processed.
    pub(crate) fn moves(&self) -> u64 {
        self.state.borrow().moves
    }

    /// Whether the drag is over a receiver whose enter has been announced,
    /// accepting or not.
    pub(crate) fn is_over_receiver(&self) -> bool {
        self.state
            .borrow()
            .entered_targets
            .iter()
            .any(|entered_target| {
                entered_target.is_announced() && !entered_target.left_during_enter
            })
    }

    /// The action the currently accepting receiver answered on the latest
    /// completed move, or `None` when ended or nothing accepts.
    pub(crate) fn accepted_action(&self) -> Option<TransferActions> {
        let state = self.state.borrow();
        if state.ended {
            return None;
        }
        state.accepting.as_ref().map(|accepting| accepting.action)
    }

    /// Whether `receiver` under `key` is currently announced and entered.
    fn is_entered(&self, key: &LocalPayloadTarget, receiver: &Rc<dyn DropReceiver>) -> bool {
        let state = self.state.borrow();
        !state.ended
            && state.entered_targets.iter().any(|entered_target| {
                entered_target.is(key, receiver)
                    && entered_target.is_announced()
                    && !entered_target.left_during_enter
            })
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
        let (leaving, hits_plan, this_move) = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                drop(state);
                for hit in hits {
                    failure.retire(hit);
                }
                failure.finish();
                return None;
            }
            let leaving: Vec<(LocalPayloadTarget, Rc<dyn DropReceiver>)> = state
                .entered_targets
                .iter()
                .filter(|entered_target| {
                    !hits
                        .iter()
                        .any(|hit| hit.is_same(&entered_target.key, &entered_target.receiver))
                })
                .map(|entered_target| {
                    (
                        entered_target.key.clone(),
                        Rc::clone(&entered_target.receiver),
                    )
                })
                .collect();
            let hits_plan: Vec<Step> = hits
                .iter()
                .map(|hit| Step {
                    receiver: Rc::clone(&hit.receiver),
                    key: hit.key.clone(),
                    lane: hit.lane.clone(),
                    point: DragPoint {
                        global,
                        local: hit.local,
                        time,
                    },
                })
                .collect();
            state.moves = state
                .moves
                .checked_add(1)
                .expect("BUG: fewer than 2^64 moves per drag");
            state.latest_allowed = view.allowed();
            let this_move = state.moves;
            (leaving, hits_plan, this_move)
        };
        // Remove each leaving receiver only right before invoking its `drag_left`,
        // and stop if a re-entrant move or finish superseded `this_move`.
        for (key, receiver) in &leaving {
            let should_leave = {
                let mut state = self.state.borrow_mut();
                if state.ended || state.moves != this_move {
                    break;
                }
                let Some(index) = state
                    .entered_targets
                    .iter()
                    .position(|entered_target| entered_target.is(key, receiver))
                else {
                    continue;
                };
                if state.entered_targets[index].is_announced() {
                    let _ = state.entered_targets.remove(index);
                    true
                } else {
                    // Still inside an outer `drag_entered`: keep the slot marked
                    // so a re-entrant move back onto it does not fire a duplicate
                    // nested `drag_entered`; the outer enter delivers `drag_left`
                    // if `left_during_enter` is still set when it returns.
                    state.entered_targets[index].left_during_enter = true;
                    false
                }
            };
            if should_leave {
                failure.invoke(|| receiver.drag_left(&self.seen_by(view, key)));
            }
        }
        enum CallKind {
            Enter(u64),
            Move,
        }
        let mut answers: Vec<(
            LocalPayloadTarget,
            Rc<dyn DropReceiver>,
            InteractionDispatchHandle,
            DropFeedback,
        )> = Vec::new();
        for step in &hits_plan {
            let call = {
                let mut state = self.state.borrow_mut();
                if state.ended || state.moves != this_move {
                    break;
                }
                if let Some(entered_target) = state
                    .entered_targets
                    .iter_mut()
                    .find(|entered_target| entered_target.is(&step.key, &step.receiver))
                {
                    entered_target.point = step.point;
                    entered_target.left_during_enter = false;
                    if entered_target.is_announced() {
                        Some(CallKind::Move)
                    } else {
                        // Still inside an outer `drag_entered` for this receiver:
                        // do not deliver `drag_moved` before `drag_entered` returns.
                        None
                    }
                } else {
                    state.next_enter_seq = state
                        .next_enter_seq
                        .checked_add(1)
                        .expect("BUG: fewer than 2^64 receiver entries per drag");
                    let enter_seq = state.next_enter_seq;
                    state.entered_targets.push(EnteredTarget {
                        key: step.key.clone(),
                        receiver: Rc::clone(&step.receiver),
                        lane: step.lane.clone(),
                        enter_seq,
                        arrival: Arrival::Entering,
                        left_during_enter: false,
                        point: step.point,
                        spring: None,
                    });
                    Some(CallKind::Enter(enter_seq))
                }
            };
            let Some(call) = call else {
                continue;
            };
            match call {
                CallKind::Enter(enter_seq) => {
                    self.record.enter_receiver(&step.key, &step.receiver);
                    let answer = failure.invoke(|| {
                        step.receiver
                            .drag_entered(&self.seen_by(view, &step.key), step.point)
                    });
                    let spring = failure.invoke(|| step.receiver.spring_loading()).flatten();
                    let (removed, still_current, superseded_keep, latest_allowed) = {
                        let mut state = self.state.borrow_mut();
                        let still_current = !state.ended && state.moves == this_move;
                        let latest_allowed = state.latest_allowed;
                        match state.entered_targets.iter().position(|e| {
                            e.enter_seq == enter_seq && e.is(&step.key, &step.receiver)
                        }) {
                            Some(index) if state.entered_targets[index].left_during_enter => {
                                let _ = state.entered_targets.remove(index);
                                if !state.entered_targets.iter().any(|e| !e.left_during_enter) {
                                    state.autoscroll = None;
                                }
                                (true, still_current, false, latest_allowed)
                            }
                            Some(index) => {
                                let entered_target = &mut state.entered_targets[index];
                                let spring_since = entered_target.point.time;
                                entered_target.arrival = Arrival::Announced;
                                entered_target.spring =
                                    spring.map(|SpringLoading { delay }| Spring {
                                        delay,
                                        since: spring_since,
                                        fired: false,
                                    });
                                (
                                    false,
                                    still_current,
                                    !state.ended && !still_current,
                                    latest_allowed,
                                )
                            }
                            None => (true, still_current, false, latest_allowed),
                        }
                    };
                    if removed {
                        // Removed (or marked left) while its enter ran: the remover
                        // left it unannounced, so the leave is owed here.
                        failure.invoke(|| step.receiver.drag_left(&self.seen_by(view, &step.key)));
                    } else if still_current && let Some(answer) = answer {
                        answers.push((
                            step.key.clone(),
                            Rc::clone(&step.receiver),
                            step.lane.clone(),
                            answer,
                        ));
                    } else if superseded_keep
                        && let Some(answer) = answer
                        && still_registered(&step.lane, &step.key, &step.receiver)
                        && let Some(accepted_mask) =
                            answer.accept.map(|accept| accept & latest_allowed)
                        && let Some(action) = single_action(accepted_mask)
                    {
                        // A re-entrant move ran while `drag_entered` was on the stack
                        // and skipped this unannounced receiver. If it is still
                        // entered and outranks the current `accepting` in innermost-
                        // first order, promote its acceptance using the latest move's
                        // allowed mask.
                        let retired = {
                            let mut state = self.state.borrow_mut();
                            let my_pos = state
                                .entered_targets
                                .iter()
                                .position(|e| e.enter_seq == enter_seq && !e.left_during_enter);
                            let current_pos = state.accepting.as_ref().and_then(|acc| {
                                state
                                    .entered_targets
                                    .iter()
                                    .position(|e| e.is(&acc.key, &acc.receiver))
                            });
                            if let Some(my_pos) = my_pos
                                && current_pos.is_none_or(|cur| my_pos < cur)
                            {
                                state.accepting.replace(Accepting {
                                    key: step.key.clone(),
                                    receiver: Rc::clone(&step.receiver),
                                    action,
                                    accepted_mask,
                                })
                            } else {
                                None
                            }
                        };
                        failure.retire(retired);
                    }
                }
                CallKind::Move => {
                    if let Some(answer) = failure.invoke(|| {
                        step.receiver
                            .drag_moved(&self.seen_by(view, &step.key), step.point)
                    }) {
                        let still_current = {
                            let state = self.state.borrow();
                            !state.ended && state.moves == this_move
                        };
                        if still_current {
                            answers.push((
                                step.key.clone(),
                                Rc::clone(&step.receiver),
                                step.lane.clone(),
                                answer,
                            ));
                        }
                    }
                }
            }
        }
        // Keep `state.entered` in hit-test (innermost-first) order and refresh
        // the autoscroll clock when `this_move` is still the latest move.
        {
            let mut state = self.state.borrow_mut();
            if !state.ended && state.moves == this_move {
                let mut existing = std::mem::take(&mut state.entered_targets);
                let mut ordered = Vec::with_capacity(existing.len());
                for step in &hits_plan {
                    if let Some(index) = existing
                        .iter()
                        .position(|e| e.is(&step.key, &step.receiver))
                    {
                        ordered.push(existing.remove(index));
                    }
                }
                ordered.extend(existing);
                state.entered_targets = ordered;
                if state.entered_targets.iter().any(|e| !e.left_during_enter) {
                    // A move keeps the clock of frames already running, so a drag
                    // moving every frame does not lose the time between them.
                    let clock = state.autoscroll.get_or_insert(AutoscrollClock {
                        since: time,
                        scrolling: false,
                    });
                    if clock.since.is_none() {
                        clock.since = time;
                    }
                } else {
                    state.autoscroll = None;
                }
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
                    state.entered_targets.iter().any(|entered_target| {
                        entered_target.is(&cand.key, &cand.receiver)
                            && !entered_target.left_during_enter
                    })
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
        for item in leaving {
            failure.retire(item);
        }
        for step in hits_plan {
            failure.retire(step);
        }
        for hit in hits {
            failure.retire(hit);
        }
        failure.finish();
        action
    }

    /// End the drag. With `drop` naming the action the drop resolved to, the
    /// receiver that accepted the last move takes it, if it is still
    /// registered; every other receiver that was entered, a declined one
    /// included, gets its one leave. Idempotent.
    pub(crate) fn finish(
        &self,
        view: &DragView<'_>,
        drop: Option<TransferActions>,
    ) -> DropDisposition {
        let mut failure = ClosePanic::new();
        let (recipient, others) = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                if drop.is_some() {
                    self.record.requests.drop_unmet();
                }
                return DropDisposition::NoRecipient;
            }
            state.ended = true;
            state.autoscroll = None;
            let accepting = state.accepting.take();
            let mut entered_targets = std::mem::take(&mut state.entered_targets);
            let recipient = match (drop, accepting) {
                (Some(action), Some(accepting))
                    if !action.is_empty() && accepting.accepted_mask.contains(action) =>
                {
                    entered_targets
                        .iter()
                        .position(|e| {
                            e.is(&accepting.key, &accepting.receiver)
                                && e.is_announced()
                                && e.is_registered()
                        })
                        .map(|index| (entered_targets.remove(index), action))
                }
                _ => None,
            };
            state.dropping = recipient.is_some();
            (recipient, entered_targets)
        };
        for other in others {
            if other.is_announced() {
                failure.invoke(|| other.receiver.drag_left(&self.seen_by(view, &other.key)));
            }
            failure.retire(other);
        }
        let mut drop_disposition = DropDisposition::NoRecipient;
        if let Some((entered_target, action)) = recipient {
            self.record.requests.drop_reaches(entered_target.key.id());
            let taken = failure.invoke(|| {
                let view = self.seen_by(view, &entered_target.key);
                entered_target
                    .receiver
                    .dropped(&view, entered_target.point, action);
            });
            self.record.requests.drop_told(taken.is_none());
            failure.retire(entered_target);
            drop_disposition = DropDisposition::Delivered;
        } else if drop.is_some() {
            self.record.requests.drop_unmet();
        }
        failure.finish();
        drop_disposition
    }

    /// Advance the hover to `now`: receivers whose registration went away
    /// leave, the spring-loading of every receiver hovered past its delay
    /// runs once per hover, and one autoscroll frame runs.
    pub(crate) fn tick(&self, view: &DragView<'_>, now: EventTime) -> TickChanges {
        let mut failure = ClosePanic::new();
        self.leave_unregistered(view, &mut failure);
        self.spring_load(view, now, &mut failure);
        let scrolled = self.autoscroll_frame(view, now, &mut failure);
        failure.finish();
        TickChanges { scrolled }
    }

    /// Whether `hits` names the exact same entered receivers at the same local
    /// positions as the last move, so a resting-pointer recheck after a repaint
    /// does not trigger redundant `drag_moved` callbacks or frame loops.
    pub(crate) fn matches_entered(&self, hits: &[ResolvedReceiver]) -> bool {
        let state = self.state.borrow();
        if state.ended {
            return false;
        }
        let active: Vec<&EnteredTarget> = state
            .entered_targets
            .iter()
            .filter(|entered_target| !entered_target.left_during_enter)
            .collect();
        if active.len() != hits.len() {
            return false;
        }
        active.iter().zip(hits.iter()).all(|(entered_target, hit)| {
            entered_target.is(&hit.key, &hit.receiver)
                && entered_target.point.local == hit.local
                && entered_target.is_registered()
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
            !state.entered_targets.iter().any(|entered_target| {
                entered_target.is(&accepting.key, &accepting.receiver)
                    && entered_target.is_registered()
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
            let (kept, gone): (Vec<EnteredTarget>, Vec<EnteredTarget>) =
                std::mem::take(&mut state.entered_targets)
                    .into_iter()
                    .partition(EnteredTarget::is_registered);
            state.entered_targets = kept;
            let lost = state.accepting.as_ref().is_some_and(|accepting| {
                gone.iter()
                    .any(|entered_target| entered_target.is(&accepting.key, &accepting.receiver))
            });
            if lost {
                state.accepting = None;
                state.owe_withdrawal();
            }
            gone
        };
        // Every entry in `gone` was already removed from `state.entered` and
        // will not be visited by `finish()`; each announced one is owed its
        // `drag_left` even if an earlier callback ends the drag. Retire each
        // receiver under containment so a panicking `Drop` cannot skip later
        // receivers or replace an earlier failure.
        for entered_target in gone {
            if entered_target.is_announced() {
                failure.invoke(|| {
                    entered_target
                        .receiver
                        .drag_left(&self.seen_by(view, &entered_target.key));
                });
            }
            failure.retire(entered_target);
        }
    }

    fn spring_load(&self, view: &DragView<'_>, now: EventTime, failure: &mut ClosePanic) {
        let due: Vec<(LocalPayloadTarget, Rc<dyn DropReceiver>)> = {
            let mut state = self.state.borrow_mut();
            if state.ended {
                return;
            }
            state
                .entered_targets
                .iter_mut()
                .filter_map(|entered_target| {
                    let spring = entered_target.spring.as_mut()?;
                    let since = *spring.since.get_or_insert(now);
                    if spring.fired || now.saturating_duration_since(since) < spring.delay {
                        return None;
                    }
                    spring.fired = true;
                    Some((
                        entered_target.key.clone(),
                        Rc::clone(&entered_target.receiver),
                    ))
                })
                .collect()
        };
        let mut stopped = false;
        for (key, receiver) in due {
            if !stopped {
                if self.is_ended() {
                    stopped = true;
                } else if self.is_entered(&key, &receiver) {
                    failure.invoke(|| receiver.spring_loaded(&self.seen_by(view, &key)));
                }
            }
            failure.retire((key, receiver));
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
                .entered_targets
                .iter()
                .filter(|entered_target| entered_target.is_announced())
                .map(|entered_target| {
                    (
                        entered_target.key.clone(),
                        Rc::clone(&entered_target.receiver),
                        entered_target.point,
                    )
                })
                .collect();
            (elapsed, state.moves, candidates)
        };
        let mut scrolling = false;
        let mut stopped = false;
        for (key, receiver, point) in candidates {
            if !stopped {
                if self.is_ended() {
                    stopped = true;
                } else if self.is_entered(&key, &receiver) {
                    // A receiver that panicked scrolls nothing; the next one out is asked.
                    if failure
                        .invoke(|| receiver.autoscroll(&self.seen_by(view, &key), point, elapsed))
                        == Some(Autoscroll::Scrolling)
                    {
                        scrolling = true;
                        stopped = true;
                    }
                }
            }
            failure.retire((key, receiver));
        }
        if self.is_ended() {
            return false;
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
        let springs = state.entered_targets.iter().filter_map(|entered_target| {
            let spring = entered_target.spring.as_ref()?;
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
                DropDisposition::NoRecipient,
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
                DropDisposition::NoRecipient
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
                DropDisposition::NoRecipient,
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
