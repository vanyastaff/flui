//! What the receivers of one drag asked it for, and how its drop ended.
//!
//! A source of a move deletes its original once it hears that the drop is done, so one record
//! answers for that: every request is logged under the receiver that made it, and the drop is
//! [`Taken`](DropConclusion::Taken) only when the receiver that took it has the data
//! ([`Log::conclusion`]). In-window sessions, pastes and offers of the OS are judged by the same
//! record (ADR-0312 §4).

use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::transfer::DropConclusion;
use slab::Slab;

use crate::pointer::LocalPayloadId;

/// How the owner is woken from another thread: a request made from a drop
/// resolves or is dropped there, and the owner's loop may be asleep.
pub type OwnerWake = Arc<dyn Fn() + Send + Sync>;

/// The requests of one drag, over every window it hovers. A request outlives the hover that made
/// it and may end on any thread, so the record is shared with each ([`Pending`]).
#[derive(Default)]
pub(crate) struct Requests {
    log: CrossThreadMutex<Log>,
    /// `None` for a session in its own runtime, whose requests are answered as they are made.
    wake: Option<OwnerWake>,
}

#[derive(Default)]
struct Log {
    pending_request: Slab<PendingRequest>,
    /// What each receiver has to show for the requests that ended: at most one entry per receiver
    /// and [`Outcome`].
    ended: Vec<(LocalPayloadId, Outcome)>,
    drop: DropStage,
}

#[derive(Clone, Copy)]
struct PendingRequest {
    by: LocalPayloadId,
    origin: RequestOrigin,
    /// Its payload is in memory, so a drop does not wait for the receiver to read it.
    in_memory: bool,
}

/// When a request was made, and by whom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RequestOrigin {
    /// Before the drop.
    Hovering,
    /// As the receiver took the drop.
    AtDrop,
    /// Before the drop, by a receiver another one replaced under its ticket. The new one may share
    /// what the request brings, which the record cannot see.
    Formerly,
}

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The receiver was given the data.
    Given,
    /// It resolved without the data: the source or the OS failed it, or it was past the
    /// receiver's limit.
    Refused,
    /// The receiver dropped it unresolved.
    LetGo,
}

/// What an ended request says of the drop its receiver took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// The receiver has data of the drag, asked for as it took the drop or before.
    Given { at_drop: bool },
    /// The receiver lacks something it counted on as it took the drop, whatever else it has.
    Lacking,
    /// A request of the hover was unanswered at the drop and ended without its data, let go of or
    /// made by the receiver before this one: the receiver has what it needs only where it was given
    /// something it asked for at the drop.
    Unread,
    /// The receiver was left with nothing, unless another request of it was given.
    Empty,
}

/// How far the drop is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum DropStage {
    /// The drag hovers, or left.
    #[default]
    Hovering,
    /// It dropped, and the receivers it entered hear so, the one that takes it last.
    Dropping,
    /// This receiver is being told of the drop, and may ask for its data.
    Delivering(LocalPayloadId),
    /// This receiver was told, and returned.
    Told(LocalPayloadId),
    /// No receiver took the drop, or the one that did failed.
    Lost,
}

impl Requests {
    pub(crate) fn waking(wake: OwnerWake) -> Arc<Self> {
        Arc::new(Self {
            log: CrossThreadMutex::default(),
            wake: Some(wake),
        })
    }

    /// Whether the drag has not dropped and no request of it is awaited.
    pub(crate) fn is_idle_hover(&self) -> bool {
        let log = self.log.lock();
        log.drop == DropStage::Hovering && !log.is_waiting()
    }

    /// Whether the drag dropped, however its drop ended.
    pub(crate) fn has_dropped(&self) -> bool {
        self.log.lock().drop != DropStage::Hovering
    }

    /// The drag dropped, and its receivers are about to hear so.
    ///
    /// Returns `true` when this call transitions the offer from `Hovering` to
    /// `Dropping`, and `false` when an earlier drop already stands so a second
    /// drop or sibling refusal cannot overwrite it.
    pub(crate) fn drop_begins(&self) -> bool {
        let mut log = self.log.lock();
        if log.drop == DropStage::Hovering {
            log.drop = DropStage::Dropping;
            true
        } else {
            false
        }
    }

    /// `receiver` is being told of the drop.
    pub(crate) fn drop_reaches(&self, receiver: LocalPayloadId) {
        self.log.lock().drop = DropStage::Delivering(receiver);
    }

    /// The receiver the drop reached returned, or `failed` taking it.
    pub(crate) fn drop_told(&self, failed: bool) {
        let mut log = self.log.lock();
        if let DropStage::Delivering(receiver) = log.drop {
            log.drop = if failed {
                DropStage::Lost
            } else {
                DropStage::Told(receiver)
            };
        }
    }

    /// No receiver takes the drop. One it reached already stands.
    pub(crate) fn drop_unmet(&self) {
        let mut log = self.log.lock();
        if matches!(log.drop, DropStage::Hovering | DropStage::Dropping) {
            log.drop = DropStage::Lost;
        }
    }

    /// How the drop ended, once a receiver was told of it, or none was, and no request of the drag
    /// is awaited: the OS closes the offer with its drop, under every receiver that still reads.
    pub(crate) fn conclusion(&self) -> Option<DropConclusion> {
        self.log.lock().conclusion()
    }

    /// `by` looked for a format or a Rust value, and the drag had it or not. A look while the drag
    /// hovers says nothing: the receiver answers the drag knowing what it saw, and a value is lent
    /// for the callback alone.
    pub(crate) fn looked(&self, by: LocalPayloadId, found: bool) {
        let mut log = self.log.lock();
        if log.is_taking(by) {
            let outcome = if found {
                Outcome::Given { at_drop: true }
            } else {
                Outcome::Empty
            };
            log.note(by, outcome);
        }
    }

    /// Another receiver entered under the ticket `by`. What became of the requests of the one before
    /// it says nothing of it.
    pub(crate) fn replaced(&self, by: LocalPayloadId) {
        let mut log = self.log.lock();
        log.ended.retain(|(asker, _)| *asker != by);
        for (_, request) in &mut log.pending_request {
            if request.by == by {
                request.origin = RequestOrigin::Formerly;
            }
        }
    }

    /// `by` made a request that is answered later.
    pub(crate) fn awaited(self: &Arc<Self>, by: LocalPayloadId) -> Pending {
        let mut log = self.log.lock();
        let request = log.asked_by(by);
        let key = log.pending_request.insert(request);
        Pending {
            requests: Arc::clone(self),
            key,
            answer: Answer::LetGo,
        }
    }
}

impl Log {
    fn is_taking(&self, by: LocalPayloadId) -> bool {
        self.drop == DropStage::Delivering(by)
    }

    /// A request `by` makes now.
    fn asked_by(&self, by: LocalPayloadId) -> PendingRequest {
        let origin = if self.is_taking(by) {
            RequestOrigin::AtDrop
        } else {
            RequestOrigin::Hovering
        };
        PendingRequest {
            by,
            origin,
            in_memory: false,
        }
    }

    /// Whether a drop waits for a request.
    fn is_waiting(&self) -> bool {
        self.pending_request
            .iter()
            .any(|(_, request)| !request.in_memory)
    }

    /// A request ended as `answer` says. One that ended before the drop is not held against the
    /// receiver's other data: it took the drop knowing.
    fn end(&mut self, request: PendingRequest, answer: Answer) {
        let hovering = self.drop == DropStage::Hovering;
        let outcome = match (answer, request.origin) {
            (Answer::Given, RequestOrigin::AtDrop) => Outcome::Given { at_drop: true },
            (Answer::Given, RequestOrigin::Hovering) => Outcome::Given { at_drop: false },
            (Answer::Given, RequestOrigin::Formerly) => return,
            (Answer::LetGo, _) if request.in_memory => return,
            (_, RequestOrigin::Formerly) if hovering => return,
            (_, _) if hovering => Outcome::Empty,
            (Answer::LetGo, RequestOrigin::Hovering) | (_, RequestOrigin::Formerly) => {
                Outcome::Unread
            }
            (Answer::Refused | Answer::LetGo, _) => Outcome::Lacking,
        };
        self.note(request.by, outcome);
    }

    fn note(&mut self, by: LocalPayloadId, outcome: Outcome) {
        if !self.ended.contains(&(by, outcome)) {
            self.ended.push((by, outcome));
        }
    }

    /// The receiver that took the drop answers for it: it has the data where it lacks nothing it
    /// counted on, let go of nothing it did not get another way, and was not left with nothing. One
    /// that asked for nothing at all needed none.
    fn conclusion(&self) -> Option<DropConclusion> {
        if self.is_waiting() {
            return None;
        }
        let taker = match self.drop {
            DropStage::Told(taker) => taker,
            DropStage::Lost => return Some(DropConclusion::Failed),
            DropStage::Hovering | DropStage::Dropping | DropStage::Delivering(_) => return None,
        };
        let has = |outcome| self.ended.contains(&(taker, outcome));
        let asked_again = has(Outcome::Given { at_drop: true });
        // One in memory that the receiver holds is its to read.
        let holds = |request: &PendingRequest| {
            request.by == taker && request.origin == RequestOrigin::Hovering
        };
        let has_data = asked_again
            || has(Outcome::Given { at_drop: false })
            || self
                .pending_request
                .iter()
                .any(|(_, request)| holds(request));
        let failed = has(Outcome::Lacking)
            || (has(Outcome::Unread) && !asked_again)
            || (has(Outcome::Empty) && !has_data);
        Some(if failed {
            DropConclusion::Failed
        } else {
            DropConclusion::Taken
        })
    }
}

/// A request not answered yet. As it goes its end is logged, [`LetGo`](Answer::LetGo) unless
/// [`end`](Self::end) said otherwise, and the last one wakes the owner: it ends on any thread, with
/// the owner's loop asleep.
pub(crate) struct Pending {
    requests: Arc<Requests>,
    key: usize,
    answer: Answer,
}

impl Pending {
    pub(crate) fn end(mut self, answer: Answer) {
        self.answer = answer;
    }

    /// The payload came with the request, so a drop does not wait for the receiver to read it. One
    /// asked for at the drop is given now. One of the hover counts while the receiver holds it and
    /// once it was read: one let go of unread may only have looked whether the drag has it.
    pub(crate) fn in_memory(self) -> Option<Self> {
        let hovering = {
            let mut log = self.requests.log.lock();
            let request = &mut log.pending_request[self.key];
            request.in_memory = true;
            request.origin == RequestOrigin::Hovering
        };
        if hovering {
            return Some(self);
        }
        self.end(Answer::Given);
        None
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let last = {
            let mut log = self.requests.log.lock();
            let request = log.pending_request.remove(self.key);
            log.end(request, self.answer);
            !log.is_waiting()
        };
        if last && let Some(wake) = &self.requests.wake {
            wake();
        }
    }
}
