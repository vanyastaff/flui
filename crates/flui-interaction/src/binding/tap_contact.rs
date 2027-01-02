//! The record of one contact for the tap regions (ADR-0424 §3): the members that hear it,
//! each with its side, the hold a consuming member takes, the slop and hold latches that
//! decide a `Tap`, and the one end the members owe.
//!
//! A record is built once, in the closure that ran the down's hit test, and shared by `Rc`
//! from the contact's cached route. Every later event goes to the members it lists with the
//! sides it lists them with; no second hit test runs.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use flui_foundation::{PressId, geometry::Offset};
use smallvec::SmallVec;

use crate::{
    containment::{FirstPanic, caught, keep_first},
    events::{PointerButtons, PointerKind},
    gesture::{
        ArenaMembership, GestureArena, GestureArenaEntry, GestureArenaMember, GestureContest,
        GestureSettings,
    },
    ids::PointerId,
    pointer::{
        HitMetadata, HitTestResult, RenderId, TapContactId, TapOrigin, TapPhase, TapRegionCell,
        TapRegionEvent, TapRegionGroup, TapRegionId, TapRegionMember, TapRegionRegistry,
        TapRegionScopeMark, TapSide,
    },
};

/// How a contact ended, as the record commits it before any callback runs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum TapEnd {
    /// Released; a `Tap` follows when the contact stayed in its slop and no other member
    /// held it on its down.
    Up {
        /// Where it was released, which the slop latch reads.
        at: Option<Offset<f64>>,
    },
    /// Ended any other way.
    Cancel,
}

/// The committed end and what it owes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommittedTap {
    Up { tap: bool },
    Cancel,
}

/// The arena member the binding joins a contact with when a live consuming region is
/// outside its down (ADR-0424 §4). It claims nothing and has no feeder: alone it wins by
/// default and cancels no `Listener`.
struct BindingHold;

impl GestureArenaMember for BindingHold {
    fn accept_gesture(&self, _: GestureContest) {}
    fn reject_gesture(&self, _: GestureContest) {}
}

/// One contact's record (ADR-0424 §3).
pub(super) struct TapContact {
    contact: TapContactId,
    buttons: PointerButtons,
    kind: PointerKind,
    press: Option<PressId>,
    down_at: Offset<f64>,
    settings: GestureSettings,
    /// The live members, newest registration first, each with its side.
    members: SmallVec<[(Weak<dyn TapRegionCell>, TapSide); 4]>,
    /// The binding's hold member, when a live consuming member is outside.
    hold: Option<Rc<dyn GestureArenaMember>>,
    /// The hold's arena entry, kept for the contact's life.
    hold_entry: RefCell<Option<GestureArenaEntry>>,
    /// Latched by the first admitted sample past the hit slop.
    slop_exceeded: Cell<bool>,
    /// Latched once, before the arena closes: another member held the contact on its down.
    held_by_other: Cell<bool>,
    /// How many members, from the first, have heard the `Down`.
    heard: Cell<usize>,
    /// How many members, from the first, have already received a terminal (`Up` or `Cancel`).
    terminal_told: Cell<usize>,
    /// A delivery of the `Down` is on the stack: an end committed meanwhile is told by it.
    delivering: Cell<bool>,
    /// The committed end; the first end wins.
    end: Cell<Option<CommittedTap>>,
}

impl TapContact {
    /// The record of a down whose hit test answered `path` (and `enclosing`, for an embedded
    /// surface), or `None` when no region is registered or none is live. A `cut` path lists
    /// only the members it holds, each inside, and takes no hold.
    ///
    /// Reads each live member's group and consume flag once, here. A cell that panics is
    /// held in `first` and builds no record.
    pub(super) fn build(
        registry: &TapRegionRegistry,
        hit: (&HitTestResult, &[(RenderId, HitMetadata)], bool),
        down: (PointerKind, PointerButtons, Offset<f64>, Option<PressId>),
        settings: impl FnOnce() -> GestureSettings,
        first: &mut FirstPanic,
    ) -> Option<Rc<Self>> {
        if registry.is_empty() {
            return None;
        }
        let (path, enclosing, cut) = hit;
        let mut on_path: SmallVec<[TapRegionId; 4]> = SmallVec::new();
        let mut scopes: SmallVec<[RenderId; 2]> = SmallVec::new();
        let marks = path
            .path()
            .iter()
            .filter_map(|entry| entry.metadata.as_ref().map(|mark| (entry.target, mark)))
            .chain(enclosing.iter().map(|(id, mark)| (*id, mark)));
        for (target, mark) in marks {
            if let Some(member) = mark.downcast_ref::<TapRegionMember>() {
                on_path.push(member.id());
            } else if mark.downcast_ref::<TapRegionScopeMark>().is_some() {
                scopes.push(target);
            }
        }
        let mut built = None;
        let failure = caught(|| {
            built = Some(Self::classify(registry, &on_path, &scopes, cut));
        });
        keep_first(first, failure, "tap region classification");
        let (members, consumes) = built?;
        if members.is_empty() {
            return None;
        }
        let Ok(contact) = registry.mint_contact() else {
            tracing::warn!("tap region contact identities are exhausted; no region hears it");
            return None;
        };
        let (kind, buttons, down_at, press) = down;
        Some(Rc::new(Self {
            contact,
            buttons,
            kind,
            press,
            down_at,
            settings: settings(),
            members,
            hold: consumes.then(|| Rc::new(BindingHold) as Rc<dyn GestureArenaMember>),
            hold_entry: RefCell::new(None),
            slop_exceeded: Cell::new(false),
            held_by_other: Cell::new(false),
            heard: Cell::new(0),
            terminal_told: Cell::new(0),
            delivering: Cell::new(false),
            end: Cell::new(None),
        }))
    }

    /// The live members with their sides, and whether a live consuming member is outside.
    #[expect(
        clippy::type_complexity,
        reason = "a private pair read once where the record is built"
    )]
    fn classify(
        registry: &TapRegionRegistry,
        on_path: &[TapRegionId],
        scopes: &[RenderId],
        cut: bool,
    ) -> (SmallVec<[(Weak<dyn TapRegionCell>, TapSide); 4]>, bool) {
        let regions: SmallVec<[(TapRegionId, Rc<dyn TapRegionCell>, TapRegionGroup); 4]> = registry
            .snapshot()
            .into_iter()
            .filter_map(|(id, cell)| {
                let cell = cell.upgrade()?;
                if !cell.is_live(scopes) {
                    return None;
                }
                let group = cell.group();
                Some((id, cell, group))
            })
            .collect();
        let inside_groups: SmallVec<[TapRegionGroup; 4]> = regions
            .iter()
            .filter(|(id, _, _)| on_path.contains(id))
            .map(|(_, _, group)| *group)
            .collect();
        let mut members = SmallVec::new();
        let mut consumes = false;
        for (id, cell, group) in &regions {
            let side = if on_path.contains(id) || inside_groups.contains(group) {
                TapSide::Inside
            } else {
                TapSide::Outside
            };
            if side == TapSide::Outside {
                // A subtree the panic cut may hold the region the press was in.
                if cut {
                    continue;
                }
                consumes |= cell.consumes_outside();
            }
            members.push((Rc::downgrade(cell), side));
        }
        (members, consumes)
    }

    /// Joins `pointer`'s contest as a hold when a live consuming member is outside the down.
    /// The members it beats learn they lost now; a panic among them is held in `first`.
    pub(super) fn join_hold(
        &self,
        arena: &GestureArena,
        pointer: PointerId,
        first: &mut FirstPanic,
    ) {
        let Some(hold) = self.hold.as_ref() else {
            return;
        };
        let membership = ArenaMembership::new(arena.clone(), Rc::downgrade(hold)).holding_contact();
        let mut entry = None;
        let failure = caught(|| entry = membership.join(pointer));
        keep_first(first, failure, "tap region hold admission");
        *self.hold_entry.borrow_mut() = entry;
    }

    /// Latches whether a member other than the binding's own hold holds the contact on its
    /// down. Asked once, after the route's dispatch of the down and before the arena closes.
    pub(super) fn latch_hold(&self, arena: &GestureArena, pointer: PointerId) {
        let own: Weak<dyn GestureArenaMember> = match self.hold.as_ref() {
            Some(hold) => Rc::downgrade(hold),
            None => Weak::<BindingHold>::new(),
        };
        self.held_by_other
            .set(arena.is_held_on_down_except(pointer, &own));
    }

    /// Latches the slop on a sample of the contact the binding admitted, before it is
    /// coalesced or resampled. Allocates nothing.
    pub(super) fn latch_motion(&self, at: Offset<f64>) {
        if !self.slop_exceeded.get() && self.settings.exceeds_hit_slop(self.kind, at - self.down_at)
        {
            self.slop_exceeded.set(true);
        }
    }

    /// Whether the contact has ended.
    pub(super) fn is_ended(&self) -> bool {
        self.end.get().is_some()
    }

    fn event(&self, phase: TapPhase) -> TapRegionEvent {
        TapRegionEvent {
            press: self.press,
            ..TapRegionEvent::new(
                phase,
                self.contact,
                self.buttons,
                TapOrigin::Pointer(self.kind),
            )
        }
    }

    /// Tells the members the `Down`, one at a time, each only while the record is open and
    /// `withheld` answers no. A callback that ends the contact commits its end here; the
    /// members that heard the `Down` then hear that committed terminal (`Up` + `Tap` or
    /// `Cancel`), in the order they heard it, after that callback returned, unless `withheld`
    /// is active (in which case the caller receives the [`OwedTap`] to settle at close).
    #[must_use]
    pub(super) fn deliver_down(
        self: &Rc<Self>,
        withheld: impl Fn() -> bool,
        first: &mut FirstPanic,
    ) -> Option<OwedTap> {
        self.delivering.set(true);
        let event = self.event(TapPhase::Down);
        for (cell, side) in &self.members {
            if self.is_ended() || withheld() {
                break;
            }
            // A member that heard the `Down` owes its terminal, whether its state is
            // still there or not.
            self.heard.set(self.heard.get() + 1);
            if let Some(cell) = cell.upgrade() {
                let failure = caught(|| cell.deliver(&event, *side));
                keep_first(first, failure, "tap region down");
                keep_first(first, caught(|| drop(cell)), "tap region cell drop");
            }
        }
        self.delivering.set(false);
        if self.is_ended() {
            if withheld() {
                return (self.terminal_told.get() < self.heard.get())
                    .then(|| OwedTap(Rc::clone(self)));
            }
            self.tell_committed(&withheld, first);
            if withheld() && self.terminal_told.get() < self.heard.get() {
                return Some(OwedTap(Rc::clone(self)));
            }
        }
        None
    }

    /// Commits `end` on the record and answers what the caller owes the members: the
    /// terminal, or nothing when the record had ended already or a delivery of the `Down`
    /// on the stack owes it.
    #[must_use]
    pub(super) fn end(self: &Rc<Self>, end: TapEnd) -> Option<OwedTap> {
        if self.is_ended() {
            return None;
        }
        let committed_tap = match end {
            TapEnd::Up { at } => {
                if let Some(at) = at {
                    self.latch_motion(at);
                }
                CommittedTap::Up {
                    tap: !self.slop_exceeded.get() && !self.held_by_other.get(),
                }
            }
            TapEnd::Cancel => CommittedTap::Cancel,
        };
        self.end.set(Some(committed_tap));
        (!self.delivering.get()).then(|| OwedTap(Rc::clone(self)))
    }

    /// Tells the committed terminal (`Up`, then `Tap` where owed, or `Cancel`)
    /// to every member that heard the `Down`, stopping if `withheld` becomes true.
    fn tell_committed(&self, withheld: &impl Fn() -> bool, first: &mut FirstPanic) {
        match self.end.get() {
            Some(CommittedTap::Up { tap }) => {
                self.tell(TapPhase::Up, withheld, first);
                if tap && !withheld() {
                    self.tell(TapPhase::Tap, withheld, first);
                }
            }
            Some(CommittedTap::Cancel) | None => self.tell(TapPhase::Cancel, withheld, first),
        }
    }

    /// Tells `phase` to every member that heard the `Down`, in order, while
    /// `withheld` remains false. Terminal phases (`Up` and `Cancel`) resume
    /// from `terminal_told` so a close that interrupts delivery leaves only
    /// unnotified members owed a `Cancel`.
    fn tell(&self, phase: TapPhase, withheld: &impl Fn() -> bool, first: &mut FirstPanic) {
        let event = self.event(phase);
        let is_terminal = matches!(phase, TapPhase::Up | TapPhase::Cancel);
        let start = if is_terminal {
            self.terminal_told.get()
        } else {
            0
        };
        let heard = self.heard.get();
        for (offset, (cell, side)) in self.members.iter().take(heard).skip(start).enumerate() {
            if withheld() {
                break;
            }
            if is_terminal {
                self.terminal_told.set(start + offset + 1);
            }
            if let Some(cell) = cell.upgrade() {
                let failure = caught(|| cell.deliver(&event, *side));
                keep_first(first, failure, "tap region terminal");
                keep_first(first, caught(|| drop(cell)), "tap region cell drop");
            }
        }
    }
}

/// The terminal a record owes the members that heard its `Down`, answered by
/// [`TapContact::end`]. A caller that drops it tells nobody.
#[must_use = "the members that heard the down are owed this terminal"]
pub(super) struct OwedTap(Rc<TapContact>);

impl OwedTap {
    /// Tells the committed end: `Up`, then `Tap` where it is owed, or `Cancel`.
    pub(super) fn tell(self, first: &mut FirstPanic) {
        self.0.tell_committed(&|| false, first);
    }

    /// Tells the committed end while `withheld` remains false, returning the
    /// remaining obligation if `withheld` interrupted terminal delivery before
    /// every region that heard `Down` received its terminal.
    #[must_use]
    pub(super) fn tell_while(
        self,
        withheld: impl Fn() -> bool,
        first: &mut FirstPanic,
    ) -> Option<Self> {
        self.0.tell_committed(&withheld, first);
        (withheld() && self.0.terminal_told.get() < self.0.heard.get()).then_some(self)
    }

    /// Tells `Cancel` to every member that has not yet heard a terminal while
    /// `withheld` remains false and no failure is held yet in `first`.
    pub(super) fn tell_cancel_for_close(self, withheld: impl Fn() -> bool, first: &mut FirstPanic) {
        let event = self.0.event(TapPhase::Cancel);
        let start = self.0.terminal_told.get();
        let heard = self.0.heard.get();
        for (offset, (cell, side)) in self.0.members.iter().take(heard).skip(start).enumerate() {
            if withheld() || first.is_held() {
                break;
            }
            self.0.terminal_told.set(start + offset + 1);
            if let Some(cell) = cell.upgrade() {
                let failure = caught(|| cell.deliver(&event, *side));
                keep_first(first, failure, "tap region terminal");
                keep_first(first, caught(|| drop(cell)), "tap region cell drop");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::PointerButton;
    use crate::pointer::HitTestEntry;

    struct ReentrantUpCell {
        group: TapRegionGroup,
        contact_slot: RefCell<Option<Rc<TapContact>>>,
        phases: RefCell<Vec<TapPhase>>,
    }

    impl TapRegionCell for ReentrantUpCell {
        fn group(&self) -> TapRegionGroup {
            self.group
        }
        fn consumes_outside(&self) -> bool {
            false
        }
        fn render_id(&self) -> Option<RenderId> {
            None
        }
        fn is_live(&self, _: &[RenderId]) -> bool {
            true
        }
        fn deliver(&self, event: &TapRegionEvent, _: TapSide) {
            self.phases.borrow_mut().push(event.phase);
            if event.phase == TapPhase::Down
                && let Some(contact) = self.contact_slot.borrow().as_ref()
            {
                let owed = contact.end(TapEnd::Up {
                    at: Some(Offset::new(5.0, 5.0)),
                });
                assert!(
                    owed.is_none(),
                    "deliver_down on stack takes responsibility for terminal delivery"
                );
            }
        }
    }

    #[test]
    fn up_committed_reentrantly_during_deliver_down_tells_up_and_tap() {
        let registry = TapRegionRegistry::new();
        let group = registry.mint_group().expect("group");
        let cell = Rc::new(ReentrantUpCell {
            group,
            contact_slot: RefCell::new(None),
            phases: RefCell::new(Vec::new()),
        });
        let cell_dyn: Rc<dyn TapRegionCell> = cell.clone();
        let registration = registry
            .register(Rc::downgrade(&cell_dyn))
            .expect("register");
        let mut hit = HitTestResult::new();
        hit.add(
            HitTestEntry::new(RenderId::new(1))
                .metadata(HitMetadata::new(TapRegionMember::new(registration.id()))),
        );
        let mut first = FirstPanic::new();
        let contact = TapContact::build(
            &registry,
            (&hit, &[], false),
            (
                PointerKind::Mouse,
                PointerButtons::only(PointerButton::PRIMARY),
                Offset::new(5.0, 5.0),
                None,
            ),
            GestureSettings::default,
            &mut first,
        )
        .expect("contact built");
        *cell.contact_slot.borrow_mut() = Some(Rc::clone(&contact));
        let owed = contact.deliver_down(|| false, &mut first);
        assert!(owed.is_none());
        first.resume();

        assert_eq!(
            *cell.phases.borrow(),
            vec![TapPhase::Down, TapPhase::Up, TapPhase::Tap],
            "TapEnd::Up committed during deliver_down must deliver Up + Tap rather than Cancel"
        );
    }
}
