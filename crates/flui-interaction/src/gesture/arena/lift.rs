//! The contact a platform lifts goes to a drag (ADR-0586 §2).
//!
//! A platform that recognises the drag gesture itself asks for the drag of a
//! press before, during or after FLUI's own recognition of it. The arena names
//! the one member that may answer and, once that member has something to start,
//! ends the contest for it.

use std::any::Any;
use std::rc::{Rc, Weak};

use super::entry::ArenaEntryData;
use super::{AdmittedSuccessor, GestureArena, GestureArenaMember, GestureContest, Resolution};
use crate::gesture::arena::composition::CompositionNode;
use crate::ids::PointerId;

/// A member whose gesture a platform can lift: a drag.
pub(crate) trait LiftsContact {
    /// Make ready what starts if `contest`'s contact is lifted now, and change
    /// nothing yet. `None` when the drag does not leave its window.
    fn prepare_lift(&self, contest: GestureContest) -> Option<PreparedLift>;
}

/// What a member made ready for a lift. The member keeps a weak reference and
/// starts from it when it is accepted; a lift given up drops this, and nothing
/// of it is left to start later.
pub(crate) struct PreparedLift(#[expect(dead_code, reason = "kept alive, never read")] Rc<dyn Any>);

impl PreparedLift {
    pub(crate) fn new<T: 'static>(ready: &Rc<T>) -> Self {
        let ready: Rc<dyn Any> = Rc::<T>::clone(ready);
        Self(ready)
    }
}

/// How a member takes part when a platform lifts its contact.
#[derive(Clone, Default)]
pub(crate) enum LiftRole {
    /// It neither starts a drag nor waits for a finger at rest.
    #[default]
    None,
    /// It waits for the finger to rest, with no drag to succeed it: the rest is its own, in either order of
    /// its clock and the platform's.
    AwaitsRest,
    /// It is a drag the platform can carry.
    Drag(Weak<dyn LiftsContact>),
}

impl LiftRole {
    fn drag(&self) -> Option<&Weak<dyn LiftsContact>> {
        match self {
            Self::Drag(drag) => Some(drag),
            Self::None | Self::AwaitsRest => None,
        }
    }
}

/// The member a lift of its contact would go to.
pub(super) struct LiftCandidate {
    member: Weak<dyn GestureArenaMember>,
    drag: Weak<dyn LiftsContact>,
}

struct Lift {
    candidate: LiftCandidate,
    contest: GestureContest,
    /// The hold that won the contact, whose successor the member is.
    held_by: Option<Rc<CompositionNode>>,
}

impl ArenaEntryData {
    /// The drag that succeeds a hold of this contest, or else an immediate
    /// drag that no member's rest stands before.
    fn lift_candidate(&mut self) -> Option<LiftCandidate> {
        if self.is_open || self.is_resolved {
            return None;
        }
        self.prune_departed();
        let member = if let Some(successor) = self.chosen_successor() {
            successor
        } else if self
            .members
            .iter()
            .any(|member| matches!(self.lift_role(member), Some(LiftRole::AwaitsRest)))
        {
            return None;
        } else {
            self.members.iter().find(|member| {
                self.lift_role(member).and_then(LiftRole::drag).is_some()
                    && !self.is_blocked(member)
            })?
        };
        Some(LiftCandidate {
            member: Weak::clone(member),
            drag: self.lift_role(member)?.drag()?.clone(),
        })
    }
}

impl GestureArena {
    /// Give `pointer`'s contact to the drag a platform's lift of it starts.
    /// Returns whether one took it; otherwise the contest is as it was.
    ///
    /// Runs the application's code twice: as the member prepares, with nothing
    /// changed, and as the verdicts are told.
    pub(crate) fn lift(&self, pointer: PointerId) -> bool {
        let Some(lift) = self.lift_of(pointer) else {
            return false;
        };
        let prepared = lift
            .candidate
            .drag
            .upgrade()
            .and_then(|drag| drag.prepare_lift(lift.contest));
        let Some(prepared) = prepared else {
            return false;
        };
        // Preparing ran the application's code: the contact goes to this member only while it still
        // would, by the way it would now, since the hold may have fired meanwhile.
        let now = self.lift_of(pointer).filter(|now| {
            now.contest == lift.contest
                && Weak::ptr_eq(&now.candidate.member, &lift.candidate.member)
        });
        let Some((winner, held_by)) =
            now.and_then(|now| Some((now.candidate.member.upgrade()?, now.held_by)))
        else {
            return false;
        };
        let lifted = if let Some(hold) = &held_by {
            let handed_off = self.hand_off_carried(hold, pointer);
            drop(winner);
            handed_off
        } else if let Some(slot) = self.current_slot(pointer) {
            let pending = self.resolve_slot(pointer, &slot, Some(&winner), Resolution::Claimed);
            self.dispatch_with_candidate(pending, lift.contest, Some(winner));
            true
        } else {
            false
        };
        drop(prepared);
        lifted
    }

    fn lift_of(&self, pointer: PointerId) -> Option<Lift> {
        if self.shared.owner_closed.get() {
            return None;
        }
        if let Some(slot) = self.current_slot(pointer) {
            let candidate = slot.data.borrow_mut().lift_candidate()?;
            return Some(Lift {
                candidate,
                contest: slot.contest(),
                held_by: None,
            });
        }
        let admitted_successors = self.shared.admitted_successors.borrow();
        let mine = |admitted_successor: &&AdmittedSuccessor| {
            admitted_successor.contest.pointer() == pointer
        };
        let hold = admitted_successors
            .iter()
            .filter(mine)
            .find_map(|admitted_successor| admitted_successor.node.upgrade())?;
        let of_hold = admitted_successors
            .iter()
            .filter(mine)
            .filter(|admitted_successor| admitted_successor.is_successor_of(&hold));
        let chosen = AdmittedSuccessor::chosen(of_hold)?;
        Some(Lift {
            candidate: LiftCandidate {
                member: Weak::clone(&chosen.member),
                drag: chosen.lift.drag()?.clone(),
            },
            contest: chosen.contest,
            held_by: Some(hold),
        })
    }
}
