//! The competition state of one contact generation.

use std::rc::{Rc, Weak};

use flui_foundation::geometry::Offset;
use smallvec::SmallVec;

use super::{
    Admission, AdmissionContext, ContactRole, GestureArenaMember, GestureDisposition,
    composition::{BranchLink, CompositionKind, CompositionNode},
    lift::LiftRole,
    ownership::{MotionCandidate, PanClaimNode, motion_owner},
};
use crate::pointer::pointer_capture::ContactFeeder;

type Member = Weak<dyn GestureArenaMember>;

/// Member callbacks deferred out of the borrowed state.
///
/// Arena resolution must never invoke `accept_gesture`/`reject_gesture`
/// while the per-entry borrow is held: a member's handler may call back
/// into the arena (e.g. `reject_gesture` -> `state.reject()` ->
/// `arena.resolve`), which needs to borrow the same entry. Internal `ArenaEntryData` mutators
/// therefore return the pending notifications; the public `GestureArena`
/// methods dispatch them after releasing the borrow.
/// Pending verdicts keep only weak ownership: an earlier callback may release
/// a later member, so each member is upgraded immediately before its callback.
pub(super) type PendingNotifications = SmallVec<[(Member, GestureDisposition); 4]>;

pub(super) enum ArenaFollowUp {
    None,
    RemoveEmpty,
    DeferDefault,
    ResolveInFavorOf(Member),
}

/// How a verdict reached its winner, which decides what the contact does next.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Resolution {
    /// The contact ended, or the competition was abandoned.
    Terminal,
    /// A lone competitor won by default; the contact continues unclaimed, so
    /// the rest of the route keeps it.
    Default,
    /// The winner asked for the continuing contact: the route target feeding
    /// it takes the contact (ADR-0208 rule 5).
    Claimed,
}

/// A successor its hold's win kept admitted, for the arena to adopt.
pub(super) struct CarriedSuccessor {
    pub(super) node: Weak<CompositionNode>,
    pub(super) member: Member,
    pub(super) requested: bool,
    /// Whether it was admitted with a motion role.
    pub(super) moves: bool,
    pub(super) feeder: Option<ContactFeeder>,
    pub(super) lift: LiftRole,
}

/// Arena entry for a single pointer.
///
/// Tracks which recognizers are competing for this pointer. Inline capacity
/// of 4 avoids heap allocation for typical scenarios (tap, drag, long-press,
/// double-tap).
pub(super) struct ArenaEntryData {
    /// Members competing in this arena, in admission (route) order.
    pub(super) members: SmallVec<[Member; 4]>,
    admissions: SmallVec<[(Member, Admission); 4]>,
    requested: SmallVec<[Member; 4]>,
    /// Whether the arena is still open for new members.
    /// When open, accepts are stored as eager_winner instead of resolving
    /// immediately.
    pub(super) is_open: bool,
    /// The members that hold the contest open past its sweep. Each lets go of its own hold alone: a
    /// second member still waiting keeps the contest.
    holders: SmallVec<[Member; 1]>,
    /// Whether arena has been resolved.
    pub(super) is_resolved: bool,
    /// Eager winner - first recognizer to accept while arena is open.
    /// When arena closes, eager winner wins immediately.
    pub(super) eager_winner: Option<Member>,
    /// Whether sweep is pending (requested while held).
    pub(super) has_pending_sweep: bool,
    /// Successors the latest resolution kept admitted for their hold.
    pub(super) carried: SmallVec<[CarriedSuccessor; 1]>,
}

impl std::fmt::Debug for ArenaEntryData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArenaEntryData")
            .field("member_count", &self.members.len())
            .field("is_open", &self.is_open)
            .field("holder_count", &self.holders.len())
            .field("is_resolved", &self.is_resolved)
            .field("has_eager_winner", &self.eager_winner.is_some())
            .field("has_pending_sweep", &self.has_pending_sweep)
            .finish_non_exhaustive()
    }
}

fn contains(list: &[Member], member: &Member) -> bool {
    list.iter().any(|entry| Weak::ptr_eq(entry, member))
}

impl ArenaEntryData {
    pub(super) fn new() -> Self {
        Self {
            members: SmallVec::new(),
            admissions: SmallVec::new(),
            requested: SmallVec::new(),
            is_open: true,
            holders: SmallVec::new(),
            is_resolved: false,
            eager_winner: None,
            has_pending_sweep: false,
            carried: SmallVec::new(),
        }
    }

    fn admission(&self, member: &Member) -> Option<&Admission> {
        self.admissions
            .iter()
            .find(|(candidate, _)| Weak::ptr_eq(candidate, member))
            .map(|(_, admission)| admission)
    }

    fn branch_of(&self, member: &Member) -> Option<&BranchLink> {
        self.admission(member)?.branch.as_ref()
    }

    /// How `member` answers a platform's lift of the contact.
    pub(super) fn lift_role(&self, member: &Member) -> Option<&LiftRole> {
        self.admission(member).map(|admission| &admission.lift)
    }

    /// The successor a hand-off of this contact goes to: the earliest that asked for
    /// it, or else the earliest.
    pub(super) fn chosen_successor(&self) -> Option<&Member> {
        let mut successors = self
            .members
            .iter()
            .filter(|member| self.is_successor(member));
        let first = successors.clone().next();
        successors
            .find(|member| contains(&self.requested, member))
            .or(first)
    }

    /// A `Sequenced` successor: it never wins the arena itself.
    fn is_successor(&self, member: &Member) -> bool {
        self.branch_of(member)
            .is_some_and(|branch| branch.sequenced_successor_of().is_some())
    }

    /// A `RequireFailure` fallback whose preferred member is still competing.
    fn waits_on_failure(&self, member: &Member) -> bool {
        let Some(branch) = self.branch_of(member) else {
            return false;
        };
        self.admissions.iter().any(|(other, admission)| {
            !Weak::ptr_eq(other, member)
                && admission.branch.as_ref().is_some_and(|theirs| {
                    branch.waits_for(theirs) == Some(CompositionKind::RequireFailure)
                })
        })
    }

    pub(super) fn is_blocked(&self, member: &Member) -> bool {
        self.is_successor(member) || self.waits_on_failure(member)
    }

    fn is_fallback(&self, member: &Member) -> bool {
        self.branch_of(member).is_some_and(|branch| {
            branch.path().any(|link| {
                link.position == super::composition::CompositionBranch::Second
                    && link.node.kind == CompositionKind::RequireFailure
            })
        })
    }

    /// Members that can win the arena: every member but `Sequenced`
    /// successors, which belong to their hold's single membership.
    fn competitors(&self) -> impl Iterator<Item = &Member> {
        self.members
            .iter()
            .filter(|member| !self.is_successor(member))
    }

    /// The member a lone default resolution grants.
    pub(super) fn default_winner(&self) -> Option<Rc<dyn GestureArenaMember>> {
        self.competitors().next().and_then(Weak::upgrade)
    }

    /// Records that a release makes `member` the winner from now on.
    pub(super) fn win_on_release(&mut self, member: &Member) {
        if let Some((_, admission)) = self
            .admissions
            .iter_mut()
            .find(|(candidate, _)| Weak::ptr_eq(candidate, member))
        {
            admission.wins_on_release = true;
        }
    }

    /// Whether a live member that wins on a release competes ahead of `member`:
    /// [`Self::sweep`] gives a released contact to the first competitor, and a
    /// member that does not win on a release has left by then.
    pub(super) fn release_is_before(&self, member: &Member) -> bool {
        !self.is_resolved
            && self
                .competitors()
                .take_while(|ahead| !Weak::ptr_eq(ahead, member))
                .any(|ahead| {
                    ahead.strong_count() != 0
                        && self
                            .admission(ahead)
                            .is_some_and(|admission| admission.wins_on_release)
                })
    }

    /// Whether exactly one unblocked competitor remains in this contest.
    fn is_lone_unblocked_competitor(&self) -> bool {
        let mut competitors = self.competitors();
        matches!(
            (competitors.next(), competitors.next()),
            (Some(lone), None) if !self.is_blocked(lone)
        )
    }

    /// Close membership and report the resolution work the manager must run.
    pub(super) fn close(&mut self) -> ArenaFollowUp {
        if !self.is_open || self.is_resolved {
            return ArenaFollowUp::None;
        }
        self.is_open = false;
        self.prune_departed();
        if self.is_lone_unblocked_competitor() {
            return ArenaFollowUp::DeferDefault;
        }
        self.follow_up()
    }

    /// Accept gesture for a member.
    /// If arena is open, store as eager winner. If closed, resolve immediately.
    ///
    /// Only a current member can win: an accept from a member that already
    /// withdrew (or never joined) is ignored, since resolving in its favour
    /// would reject every remaining member and accept no one.
    ///
    /// The candidate is borrowed: the caller still owns it, so an ignored
    /// candidate that is its own last owner is dropped after the slot borrow is
    /// released, never inside it.
    #[must_use]
    pub(super) fn accept(&mut self, member: &Rc<dyn GestureArenaMember>) -> ArenaFollowUp {
        self.prune_departed();
        self.accept_identity(Rc::downgrade(member))
    }

    fn accept_identity(&mut self, identity: Member) -> ArenaFollowUp {
        if self.is_resolved || !contains(&self.members, &identity) {
            return ArenaFollowUp::None;
        }
        let blocked = self.is_blocked(&identity);
        if self.is_open || blocked {
            if !contains(&self.requested, &identity) {
                self.requested.push(identity.clone());
            }
            if self.is_open && self.eager_winner.is_none() && !blocked {
                self.eager_winner = Some(identity);
            }
            // If already have eager winner, ignore subsequent accepts
            ArenaFollowUp::None
        } else {
            ArenaFollowUp::ResolveInFavorOf(identity)
        }
    }

    /// A moving member crossed its slop with `displacement` accumulated since
    /// Down: the ownership table picks the owner among the moving members
    /// (ADR-0208 §2). A member without a motion role, or one its composition
    /// blocks, claims as an acceptance.
    #[must_use]
    pub(super) fn claim_motion(
        &mut self,
        member: &Rc<dyn GestureArenaMember>,
        displacement: Offset<f64>,
    ) -> ArenaFollowUp {
        self.prune_departed();
        let identity = Rc::downgrade(member);
        if self.is_resolved || !contains(&self.members, &identity) {
            return ArenaFollowUp::None;
        }
        let claimant_moves = self
            .admission(&identity)
            .is_some_and(|admission| admission.role.motion().is_some());
        if !claimant_moves || self.is_blocked(&identity) {
            return self.accept_identity(identity);
        }
        let owner = {
            let mut movers: SmallVec<[&Member; 4]> = SmallVec::new();
            let mut candidates: SmallVec<[MotionCandidate<'_>; 4]> = SmallVec::new();
            for candidate in &self.members {
                if self.is_blocked(candidate) {
                    continue;
                }
                let Some(admission) = self.admission(candidate) else {
                    continue;
                };
                let Some(role) = admission.role.motion().filter(|_| !admission.dormant) else {
                    continue;
                };
                movers.push(candidate);
                candidates.push(MotionCandidate {
                    role,
                    frame: admission.frame,
                    pan_claim: admission.pan_claim.as_ref(),
                });
            }
            motion_owner(&candidates, displacement)
                .map_or_else(|| identity.clone(), |index| movers[index].clone())
        };
        self.accept_identity(owner)
    }

    /// Reject gesture for a member.
    #[must_use]
    pub(super) fn reject(
        &mut self,
        member: &Rc<dyn GestureArenaMember>,
    ) -> (PendingNotifications, ArenaFollowUp) {
        let mut pending = SmallVec::new();
        if self.is_resolved {
            return (pending, ArenaFollowUp::None);
        }

        let identity = Rc::downgrade(member);
        let Some(index) = self
            .members
            .iter()
            .position(|entry| Weak::ptr_eq(entry, &identity))
        else {
            return (pending, ArenaFollowUp::None);
        };
        let rejected = self.members.remove(index);

        // Remove from eager winner if it was this member
        if self
            .eager_winner
            .as_ref()
            .is_some_and(|eager| Weak::ptr_eq(eager, &identity))
        {
            self.eager_winner = None;
        }

        // Defer the member's rejection callback (dispatched after the entry
        // borrow is released to permit arena reentry).
        pending.push((rejected, GestureDisposition::Rejected));
        self.prune_departed();

        let follow_up = if self.is_open {
            ArenaFollowUp::None
        } else {
            self.follow_up()
        };
        (pending, follow_up)
    }

    pub(super) fn follow_up(&self) -> ArenaFollowUp {
        if self.is_resolved || self.is_open {
            return ArenaFollowUp::None;
        }
        if self.members.is_empty() {
            return ArenaFollowUp::RemoveEmpty;
        }
        if let Some(eager) = self
            .eager_winner
            .clone()
            .filter(|eager| !self.is_blocked(eager))
        {
            ArenaFollowUp::ResolveInFavorOf(eager)
        } else if let Some(request) = self
            .requested
            .iter()
            .find(|request| !self.is_blocked(request))
        {
            ArenaFollowUp::ResolveInFavorOf(request.clone())
        } else if self.is_lone_unblocked_competitor() {
            ArenaFollowUp::DeferDefault
        } else {
            ArenaFollowUp::None
        }
    }

    /// Reject the `Sequenced` successors whose hold has left a closed
    /// competition: a successor never wins on its own.
    #[must_use]
    pub(super) fn reject_orphans(&mut self) -> PendingNotifications {
        let mut pending = PendingNotifications::new();
        if self.is_open || self.is_resolved {
            return pending;
        }
        self.prune_departed();
        let orphans: SmallVec<[Member; 2]> = self
            .members
            .iter()
            .filter(|member| {
                self.branch_of(member)
                    .and_then(BranchLink::sequenced_successor_of)
                    .is_some_and(|node| {
                        !self.members.iter().any(|hold| {
                            self.branch_of(hold)
                                .is_some_and(|branch| branch.is_hold_of(node))
                        })
                    })
            })
            .cloned()
            .collect();
        for orphan in orphans {
            self.members.retain(|member| !Weak::ptr_eq(member, &orphan));
            pending.push((orphan, GestureDisposition::Rejected));
        }
        self.prune_departed();
        pending
    }

    pub(super) fn withdraw(&mut self, member: &Member) -> ArenaFollowUp {
        if self.is_resolved {
            return ArenaFollowUp::None;
        }
        let Some(index) = self
            .members
            .iter()
            .position(|entry| Weak::ptr_eq(entry, member))
        else {
            return ArenaFollowUp::None;
        };
        self.members.remove(index);
        if self
            .eager_winner
            .as_ref()
            .is_some_and(|eager| Weak::ptr_eq(eager, member))
        {
            self.eager_winner = None;
        }
        self.prune_departed();
        self.follow_up()
    }

    pub(super) fn prune_departed(&mut self) {
        self.members.retain(|member| member.strong_count() != 0);
        let members = &self.members;
        self.holders.retain(|holder| contains(members, holder));
        self.admissions
            .retain(|(member, _)| contains(members, member));
        self.requested.retain(|member| contains(members, member));
        if self
            .eager_winner
            .as_ref()
            .is_some_and(|member| member.strong_count() == 0)
        {
            self.eager_winner = None;
        }
    }

    pub(super) fn has_blocked_fallback(&mut self) -> bool {
        self.prune_departed();
        self.members
            .iter()
            .any(|member| self.waits_on_failure(member))
    }

    /// Add a member to this arena.
    pub(super) fn add(
        &mut self,
        member: &Rc<dyn GestureArenaMember>,
        branch: Option<&BranchLink>,
        pan_claim: Option<&Rc<PanClaimNode>>,
        context: AdmissionContext,
    ) -> Option<PendingNotifications> {
        if !self.is_open || self.is_resolved {
            return None;
        }
        let identity = Rc::downgrade(member);
        if contains(&self.members, &identity)
            && (branch.is_some() || self.branch_of(&identity).is_some())
        {
            return None;
        }
        // Hold on Down (ADR-0208 rule 4): once a member holds the contact, a
        // member that does not move (a tap, a long press) cannot win it.
        if context.role == ContactRole::Discrete && self.is_held_on_down() {
            return None;
        }
        let rejected = if context.role == ContactRole::Hold {
            self.reject_discrete()
        } else {
            PendingNotifications::new()
        };
        self.members.push(identity.clone());
        self.admissions.push((
            identity,
            Admission {
                branch: branch.cloned(),
                pan_claim: pan_claim.cloned(),
                role: context.role,
                wins_on_release: context.wins_on_release,
                dormant: false,
                feeder: context.feeder,
                frame: context.frame,
                lift: context.lift,
            },
        ));
        Some(rejected)
    }

    /// Marks `member`'s motion role on this contact dormant or live, for
    /// the ownership table; a resolved contest keeps its verdict.
    pub(super) fn set_dormant(&mut self, member: &Member, dormant: bool) {
        if self.is_resolved {
            return;
        }
        if let Some((_, admission)) = self
            .admissions
            .iter_mut()
            .find(|(candidate, _)| Weak::ptr_eq(candidate, member))
        {
            admission.dormant = dormant;
        }
    }

    /// Whether `member` was admitted with a motion role.
    pub(super) fn moves(&self, member: &Member) -> bool {
        self.admission(member)
            .is_some_and(|admission| admission.role.motion().is_some())
    }

    /// Whether a live member holds this contact on Down.
    fn is_held_on_down(&self) -> bool {
        self.members.iter().any(|member| {
            self.admission(member)
                .is_some_and(|admission| admission.role == ContactRole::Hold)
        })
    }

    /// Whether a live member other than `except` holds this contact on Down: the latch
    /// that makes a held contact no tap, for a detector and for a tap region (ADR-0424 §4).
    pub(super) fn is_held_on_down_except(&self, except: &Member) -> bool {
        self.members.iter().any(|member| {
            !Weak::ptr_eq(member, except)
                && member.strong_count() != 0
                && self
                    .admission(member)
                    .is_some_and(|admission| admission.role == ContactRole::Hold)
        })
    }

    /// Remove every member that neither moves nor holds, for a hold that just
    /// joined; their rejections are returned for delivery.
    fn reject_discrete(&mut self) -> PendingNotifications {
        let discrete: SmallVec<[Member; 4]> = self
            .members
            .iter()
            .filter(|member| {
                self.admission(member)
                    .is_none_or(|admission| admission.role == ContactRole::Discrete)
            })
            .cloned()
            .collect();
        let mut pending = PendingNotifications::new();
        for member in discrete {
            self.members.retain(|live| !Weak::ptr_eq(live, &member));
            self.requested.retain(|live| !Weak::ptr_eq(live, &member));
            if self
                .eager_winner
                .as_ref()
                .is_some_and(|eager| Weak::ptr_eq(eager, &member))
            {
                self.eager_winner = None;
            }
            pending.push((member, GestureDisposition::Rejected));
        }
        self.prune_departed();
        pending
    }

    /// Hold the arena open for `member` (delay resolution).
    pub(super) fn hold(&mut self, member: &Member) {
        if !self.is_resolved
            && member.strong_count() != 0
            && contains(&self.members, member)
            && !contains(&self.holders, member)
        {
            self.holders.push(Weak::clone(member));
        }
    }

    /// Let go of `member`'s hold on this arena.
    pub(super) fn release(&mut self, member: &Member) {
        self.holders.retain(|holder| !Weak::ptr_eq(holder, member));
    }

    /// Whether a member that is still there holds the arena open. One that went without letting go
    /// holds nothing: the next drain delivers the sweep it kept.
    pub(super) fn is_held(&self) -> bool {
        self.holders
            .iter()
            .any(|holder| holder.strong_count() != 0 && contains(&self.members, holder))
    }

    /// Mark an empty contest resolved and clear hold/sweep/claim state so it
    /// cannot be resurrected into `retained` by a stale entry handle.
    pub(super) fn resolve_empty(&mut self) {
        self.is_resolved = true;
        self.holders.clear();
        self.has_pending_sweep = false;
        self.eager_winner = None;
        self.requested.clear();
    }

    /// Resolve the arena with a single winner.
    ///
    /// Losers are reported in registration order before winner callbacks.
    /// While the contact continues, the winner's `Sequenced` successors stay
    /// admitted in [`Self::carried`]; a winner that claimed the contact
    /// otherwise takes it for the route target feeding it (ADR-0208 rule 5).
    #[must_use]
    pub(super) fn resolve(
        &mut self,
        winner: Option<&Rc<dyn GestureArenaMember>>,
        resolution: Resolution,
    ) -> PendingNotifications {
        self.resolve_weak(winner.map(Rc::downgrade).as_ref(), resolution)
    }

    pub(super) fn resolve_weak(
        &mut self,
        winner: Option<&Member>,
        resolution: Resolution,
    ) -> PendingNotifications {
        if self.is_resolved {
            return PendingNotifications::new();
        }

        self.is_resolved = true;
        self.holders.clear();
        self.has_pending_sweep = false;
        let members = std::mem::take(&mut self.members);
        self.eager_winner = None;
        let mut losers = PendingNotifications::new();
        let mut accepted = PendingNotifications::new();
        let hold = winner
            .filter(|_| resolution != Resolution::Terminal)
            .and_then(|winner| self.branch_of(winner).cloned());

        // Explicit/eager resolution rejects every loser before
        // accepting the winner. This ordering is observable when callbacks
        // re-enter or panic.
        for member in members {
            if winner.is_some_and(|winner| Weak::ptr_eq(&member, winner)) {
                accepted.push((member, GestureDisposition::Accepted));
                continue;
            }
            let node = self
                .branch_of(&member)
                .and_then(BranchLink::sequenced_successor_of)
                .filter(|node| hold.as_ref().is_some_and(|hold| hold.is_hold_of(node)))
                .map(Rc::downgrade);
            if let Some(node) = node {
                let admission = self.admission(&member);
                let feeder = admission.and_then(|admission| admission.feeder.clone());
                let lift = admission.map_or_default(|admission| admission.lift.clone());
                self.carried.push(CarriedSuccessor {
                    node,
                    requested: contains(&self.requested, &member),
                    moves: self.moves(&member),
                    member,
                    feeder,
                    lift,
                });
            } else {
                losers.push((member, GestureDisposition::Rejected));
            }
        }

        // A carried successor still sees the contact; the owner is chosen at
        // its hand-off instead.
        if resolution == Resolution::Claimed
            && self.carried.is_empty()
            && let Some(feeder) = winner
                .and_then(|winner| self.admission(winner))
                .and_then(|admission| admission.feeder.as_ref())
        {
            feeder.hand_off();
        }

        self.requested.clear();
        losers.extend(accepted);
        losers
    }

    /// Sweep ordering is intentionally different from an explicit
    /// resolution: the front competitor is accepted first, then every other
    /// member is rejected in registration order.
    #[must_use]
    pub(super) fn sweep(&mut self) -> PendingNotifications {
        let mut pending = PendingNotifications::new();
        if self.is_resolved {
            return pending;
        }
        self.prune_departed();
        if let Some(request) = self
            .requested
            .iter()
            .find(|request| !self.is_blocked(request) && self.is_fallback(request))
            .cloned()
        {
            return self.resolve_weak(Some(&request), Resolution::Terminal);
        }
        let winner = self.competitors().next().cloned();
        self.is_resolved = true;
        self.holders.clear();
        self.has_pending_sweep = false;
        let members = std::mem::take(&mut self.members);
        self.eager_winner = None;
        self.requested.clear();
        if let Some(winner) = &winner {
            pending.push((winner.clone(), GestureDisposition::Accepted));
        }
        pending.extend(
            members
                .into_iter()
                .filter(|member| {
                    member.strong_count() != 0
                        && winner
                            .as_ref()
                            .is_none_or(|winner| !Weak::ptr_eq(member, winner))
                })
                .map(|member| (member, GestureDisposition::Rejected)),
        );
        pending
    }
}
