//! Slot storage for the render tree, with a lease for the layout walk.
//!
//! A [`NodeSlab`] is a [`PagedVec`] of slots with a free list and a [`SealedGenSlots`] ledger
//! beside it, and the only place that mints a [`RenderId`] or empties a slot. Each slot has a
//! header (its occupant's count, an in-flight bit, the parent link and where it last sat among its
//! siblings, all outside the `UnsafeCell`) and a state: vacant, occupied by a [`RenderNode`], or
//! retired. The layout walk takes one [`TreeLease`] and enters slots one at a time as it reaches
//! them, instead of borrowing every node of the dirty subtree up front; an [`EnteredNode`] is the
//! walk's only way to a node.
//!
//! # Counts and the seal
//!
//! The ledger mints the counts under the seal the slab's owner leased (ADR-0313, ADR-0565): it
//! holds the one a slot's occupant was given, or, while the slot is vacant, the one its next id
//! will carry. Emptying a slot commits the ledger's step, so every id of the old occupant goes
//! stale. A slot at [`Count::LAST`] has no step: its removal closes it ([`SlotState::Retired`])
//! and it never returns to the free list. The header holds the occupant's count as a 4-byte
//! `Option<Count>` (`None` without an occupant). A resolve asks [`SealedGenSlots::holds`]:
//! `None` lowers to 0 and compares against [`SealedGenSlots::count_of`] the id, which is the id's
//! count for an id of this ledger and above every count, never 0, for an id of another owner or a
//! fixture id. One comparison in the slot the node is in is the whole check of a resolve.
//!
//! # Lease invariants
//!
//! 1. A lease holds the slab's exclusive borrow for its whole life, so nothing inserts or removes
//!    while it exists, every slot stays in place, and no header names another occupant.
//! 2. A reference into a slot's node exists only through an [`EnteredNode`]. [`TreeLease::enter`]
//!    makes one only after setting the slot's in-flight bit and refuses a slot whose bit is set,
//!    and the entry clears the bit when it drops, so at most one entry, and through it at most
//!    one `&mut RenderNode`, is live per slot.
//! 3. The state sits in an `UnsafeCell` and the headers outside it, so a `&Slot`, or the shared
//!    borrow of a page it is reached through, made while the slot's node is borrowed up the call
//!    stack claims no memory that borrow covers.
//!
//! [`Count::LAST`]: flui_foundation::generation::Count::LAST

#![expect(
    unsafe_code,
    reason = "a node is lent out of its `UnsafeCell` under the invariants in the module docs"
)]

use std::cell::{Cell, UnsafeCell};
use std::marker::PhantomData;
use std::ptr::NonNull;

use flui_foundation::generation::{Count, SealedGenSlots, SlotName};
use flui_foundation::{PagedVec, RenderId, markers};

use super::node::{RemovedNode, RenderNode};

/// The ledger of the render slab: a count per slot under the owner's seal.
pub(super) type Ledger = SealedGenSlots<markers::Render>;

/// What a slot holds. The node passes clippy's 200-byte variant gap only on some targets and
/// profiles: it is smaller where pointers are 32 bits, and in a Windows release build.
#[allow(
    clippy::large_enum_variant,
    reason = "a vacant slot is the rare, short-lived state; boxing the node would put an allocation on every insert"
)]
enum SlotState {
    /// No node. `next_free` is the next vacant slot in the free list.
    Vacant {
        next_free: Option<u32>,
    },
    Occupied(RenderNode),
    /// Closed at the slot's last count: no node, and never on the free list again.
    Retired,
}

/// Packed single-byte header flags on a [`Slot`], keeping the header inside two 64-bit words.
struct SlotFlags(Cell<u8>);

impl SlotFlags {
    const IN_FLIGHT: u8 = 1 << 0;
    const IN_TEARDOWN: u8 = 1 << 1;
    const IN_CHILD_LIST: u8 = 1 << 2;

    const fn empty() -> Self {
        Self(Cell::new(0))
    }

    #[inline]
    fn clear(&self) {
        self.0.set(0);
    }

    #[inline]
    fn contains(&self, bit: u8) -> bool {
        self.0.get() & bit != 0
    }

    #[inline]
    fn set(&self, bit: u8, enabled: bool) -> bool {
        let old = self.0.get();
        let next = if enabled { old | bit } else { old & !bit };
        self.0.set(next);
        old & bit != 0
    }
}

struct Slot {
    /// The count of the occupant, `None` while the state is not [`SlotState::Occupied`]: what an
    /// id is checked against, readable while the state is borrowed. Set at insert and cleared at
    /// vacate, through `&mut NodeSlab` alone. `Count` wraps `NonZeroU32`, so `Option<Count>` stays
    /// 4 bytes with `None` represented as 0.
    occupant: Option<Count>,
    /// The occupant's parent, written by [`NodeSlab::set_parent`] alone. It lives here and not in
    /// the node, so the walk can check a parent-to-child edge without reading a node that is
    /// borrowed.
    parent: Cell<Option<RenderId>>,
    /// Where the occupant last sat in its parent's child list, written by
    /// [`NodeSlab::set_index_in_parent`] when a lookup finds it there. A hint, not a link: every
    /// read checks it against the list, so an edit of the list that moves the child leaves it
    /// stale and nothing else, as does a new occupant that finds its predecessor's place here. A
    /// `u16`, so the header stays in the padding before `state`.
    index_in_parent: Cell<u16>,
    /// Packed `in_flight`, `in_teardown`, and transient `in_child_list` bits.
    flags: SlotFlags,
    state: UnsafeCell<SlotState>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Slot>() == size_of::<SlotState>() + 16);

impl Slot {
    /// An occupied slot for `node`, whose id the ledger minted as `id`.
    fn occupied_by(id: RenderId, node: RenderNode) -> Self {
        Self {
            occupant: Some(id.name().count()),
            parent: Cell::new(None),
            index_in_parent: Cell::new(0),
            flags: SlotFlags::empty(),
            state: UnsafeCell::new(SlotState::Occupied(node)),
        }
    }
}

/// Whether `id` names the node of `slot`: [`SealedGenSlots::holds`] compares the niche-packed
/// `Option<Count>` header against the count `id` carries under the ledger's seal, so an empty
/// header (`None`) equals no id and an id of another seal equals no header.
#[inline]
fn holds(slot: &Slot, ledger: &Ledger, id: RenderId) -> bool {
    let held = ledger.holds(slot.occupant, id);
    #[cfg(any(test, feature = "testing"))]
    if !held && slot.occupant.is_some() {
        refuse_a_fixture_that_names_an_occupant(ledger, id);
    }
    held
}

/// Panics when `id` is a fixture id (seal 0) whose slot is occupied at the id's count: the test
/// meant that node and holds an id its tree did not mint (ADR-0565 §2). Only a testing build
/// checks; a shipped build refuses the id like any other it does not hold.
#[cfg(any(test, feature = "testing"))]
#[cold]
#[inline(never)]
fn refuse_a_fixture_that_names_an_occupant(ledger: &Ledger, id: RenderId) {
    assert!(
        id.seal().is_some() || ledger.named(id.name()).is_none(),
        "the fixture id {id} names the occupant of slot {} at its count, and a fixture id names no \
         node of any render owner: hold the id the tree minted for that node (the one \
         `insert_render_object` or the harness returned) in place of `RenderId::new` or \
         `RenderId::fixture` (ADR-0565 §2)",
        id.index()
    );
}

/// The id of the node in slot `index`, at the count the ledger carries for it.
fn id_at(index: usize, ledger: &Ledger) -> RenderId {
    let index = u32::try_from(index).expect("BUG: a slot index is checked at insert");
    ledger
        .id_at(index)
        .expect("BUG: the ledger carries a count for every slot")
}

/// Render-node storage. Ids are slot indices with the owner's seal and the slot's count.
///
/// The slots are declared before the ledger, so a node's `Drop` runs while the ledger's seal is
/// still leased (ADR-0565 §2).
pub(super) struct NodeSlab {
    slots: PagedVec<Slot>,
    /// Each slot's count, parallel to `slots`, under the leased seal.
    ledger: Ledger,
    free_head: Option<u32>,
    len: usize,
}

impl std::fmt::Debug for NodeSlab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeSlab")
            .field("len", &self.len)
            .field("slots", &self.slots.len())
            .finish_non_exhaustive()
    }
}

impl NodeSlab {
    /// An empty slab whose ids carry the seal `ledger` leased.
    pub(super) const fn on(ledger: Ledger) -> Self {
        Self {
            slots: PagedVec::new(),
            ledger,
            free_head: None,
            len: 0,
        }
    }

    /// The id `name` names here: its slot is occupied and carries its count (ADR-0565 §4).
    pub(super) fn named(&self, name: SlotName) -> Option<RenderId> {
        let id = self.ledger.named(name)?;
        self.resolve(id).map(|_| id)
    }

    pub(super) const fn len(&self) -> usize {
        self.len
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The slot `id`'s node occupies, or `None` for a stale id.
    fn resolve(&self, id: RenderId) -> Option<&Slot> {
        self.slots
            .get(id.index() as usize)
            .filter(|slot| holds(slot, &self.ledger, id))
    }

    pub(super) fn contains(&self, id: RenderId) -> bool {
        self.get(id).is_some()
    }

    pub(super) fn get(&self, id: RenderId) -> Option<&RenderNode> {
        let slot = self.resolve(id)?;
        // SAFETY: `&self` excludes a lease (a lease holds `&mut NodeSlab`) and every `&mut` into
        // a slot, so a shared read of the state is the only access.
        match unsafe { &*slot.state.get() } {
            SlotState::Occupied(node) => Some(node),
            SlotState::Vacant { .. } | SlotState::Retired => None,
        }
    }

    #[inline]
    pub(super) fn get_with_parent(&self, id: RenderId) -> Option<(&RenderNode, Option<RenderId>)> {
        let slot = self.resolve(id)?;
        let parent = slot.parent.get();
        // SAFETY: `&self` excludes a lease (a lease holds `&mut NodeSlab`) and every `&mut` into
        // a slot, so a shared read of the state is the only access.
        match unsafe { &*slot.state.get() } {
            SlotState::Occupied(node) => Some((node, parent)),
            SlotState::Vacant { .. } | SlotState::Retired => None,
        }
    }

    pub(super) fn get_mut(&mut self, id: RenderId) -> Option<&mut RenderNode> {
        let Self { slots, ledger, .. } = self;
        let slot = slots
            .get_mut(id.index() as usize)
            .filter(|slot| holds(slot, ledger, id))?;
        match slot.state.get_mut() {
            SlotState::Occupied(node) => Some(node),
            SlotState::Vacant { .. } | SlotState::Retired => None,
        }
    }

    #[inline]
    pub(super) fn get_mut_with_parent(
        &mut self,
        id: RenderId,
    ) -> Option<(&mut RenderNode, Option<RenderId>)> {
        let Self { slots, ledger, .. } = self;
        let slot = slots
            .get_mut(id.index() as usize)
            .filter(|slot| holds(slot, ledger, id))?;
        let parent = slot.parent.get();
        match slot.state.get_mut() {
            SlotState::Occupied(node) => Some((node, parent)),
            SlotState::Vacant { .. } | SlotState::Retired => None,
        }
    }

    /// Stores `node` in the first free slot, or a new one, and mints its id. A listed slot's
    /// count was stepped when it was emptied; a new slot's is the ledger's fresh first.
    pub(super) fn insert(&mut self, node: RenderNode) -> RenderId {
        let id = if let Some(head) = self.free_head {
            let id = id_at(head as usize, &self.ledger);
            let slot = &mut self.slots[head as usize];
            let SlotState::Vacant { next_free } = *slot.state.get_mut() else {
                unreachable!("BUG: the free list names a slot that is not vacant");
            };
            *slot.state.get_mut() = SlotState::Occupied(node);
            slot.occupant = Some(id.name().count());
            self.free_head = next_free;
            id
        } else {
            // Minted before the slot is pushed: a refusal leaves the slab as it was.
            let id = self.ledger.mint_fresh().unwrap_or_else(|_| {
                panic!(
                    "a render tree holds at most 2^{} slots (ADR-0565 §1); slot {} is past it",
                    flui_foundation::generation::SEALED_SLOT_BITS,
                    self.slots.len()
                )
            });
            self.slots.push(Slot::occupied_by(id, node));
            debug_assert_eq!(
                self.ledger.slot_count(),
                self.slots.len(),
                "BUG: the ledger grows with the slots"
            );
            id
        };
        self.len += 1;
        id
    }

    /// Empties the slot `id`'s node occupies and returns what is left of it, which the caller
    /// drops after its own bookkeeping. `None` for a stale id.
    pub(super) fn remove(&mut self, id: RenderId) -> Option<RemovedNode> {
        self.resolve(id)?;
        self.vacate(id.index() as usize)
    }

    /// Takes every node out, leaving each slot vacant under its next count or retired, and
    /// returns what is left of the nodes for the caller to drop after its own bookkeeping.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn take_all(&mut self) -> Vec<RemovedNode> {
        let mut nodes = Vec::with_capacity(self.len);
        for index in 0..self.slots.len() {
            nodes.extend(self.vacate(index));
        }
        nodes
    }

    /// Empties an occupied slot and commits the ledger's step, or retires the slot when the
    /// ledger has no step past its count. The step is peeked before the first write and its
    /// commit cannot fail, so the slot, the ledger and the free list are consistent on every exit.
    fn vacate(&mut self, index: usize) -> Option<RemovedNode> {
        let slot = self.slots.get_mut(index)?;
        let SlotState::Occupied(node) = slot.state.get_mut() else {
            return None;
        };
        debug_assert!(
            slot.occupant.is_some(),
            "BUG: an occupied state names its occupant"
        );
        let link =
            u32::try_from(index).expect("BUG: a slot index is checked against u32 at insert");
        let release = self.ledger.peek(link);
        let emptied = match release {
            Some(_) => SlotState::Vacant {
                next_free: self.free_head,
            },
            None => SlotState::Retired,
        };
        let removed = node.take_remains();
        // The node drops in its slot, with nothing of the user's left in it.
        *slot.state.get_mut() = emptied;
        slot.occupant = None;
        slot.parent.set(None);
        slot.flags.clear();
        if let Some(release) = release {
            self.ledger.commit(release);
            self.free_head = Some(link);
        }
        self.len -= 1;
        Some(removed)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (RenderId, &RenderNode)> + '_ {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            // SAFETY: as in `get`.
            match unsafe { &*slot.state.get() } {
                SlotState::Occupied(node) => Some((id_at(index, &self.ledger), node)),
                SlotState::Vacant { .. } | SlotState::Retired => None,
            }
        })
    }

    pub(super) fn values_mut(&mut self) -> impl Iterator<Item = &mut RenderNode> + '_ {
        self.slots
            .iter_mut()
            .filter_map(|slot| match slot.state.get_mut() {
                SlotState::Occupied(node) => Some(node),
                SlotState::Vacant { .. } | SlotState::Retired => None,
            })
    }

    /// The occupant's parent as the slot header holds it, or `None` for a stale id.
    pub(super) fn parent(&self, id: RenderId) -> Option<RenderId> {
        self.resolve(id)?.parent.get()
    }

    /// Records the occupant's parent in the slot header, where the link lives. A stale id writes
    /// nothing.
    pub(super) fn set_parent(&mut self, id: RenderId, parent: Option<RenderId>) {
        if let Some(slot) = self.resolve(id) {
            slot.parent.set(parent);
        }
    }

    /// Where the occupant last sat in its parent's child list, or `None` for a stale id: a hint
    /// the caller checks against the list ([`Self::set_index_in_parent`]).
    pub(super) fn index_in_parent(&self, id: RenderId) -> Option<u16> {
        Some(self.resolve(id)?.index_in_parent.get())
    }

    /// Records where the occupant was found in its parent's child list. A stale id writes
    /// nothing. Through `&self`, since a reader finds the position.
    pub(super) fn set_index_in_parent(&self, id: RenderId, index: u16) {
        if let Some(header) = self.resolve(id) {
            header.index_in_parent.set(index);
        }
    }

    /// Marks the occupant as a member of the open teardown, or as none. A stale id writes nothing.
    pub(super) fn set_in_teardown(&mut self, id: RenderId, member: bool) {
        if let Some(header) = self.resolve(id) {
            let _ = header.flags.set(SlotFlags::IN_TEARDOWN, member);
        }
    }

    /// Sets `in_child_list` on the occupant of `id` and returns its previous value, or `None` for
    /// a stale id.
    pub(super) fn set_in_child_list(&mut self, id: RenderId, listed: bool) -> Option<bool> {
        Some(
            self.resolve(id)?
                .flags
                .set(SlotFlags::IN_CHILD_LIST, listed),
        )
    }

    /// Whether the occupant of `id` currently carries `in_child_list`; `false` for a stale id.
    pub(super) fn in_child_list(&self, id: RenderId) -> bool {
        self.resolve(id)
            .is_some_and(|header| header.flags.contains(SlotFlags::IN_CHILD_LIST))
    }

    /// Whether the occupant and its parent are both marked; `false` for a stale id or parent.
    pub(super) fn in_teardown_with_parent(&self, id: RenderId) -> bool {
        self.resolve(id).is_some_and(|header| {
            header.flags.contains(SlotFlags::IN_TEARDOWN)
                && header
                    .parent
                    .get()
                    .and_then(|parent| self.resolve(parent))
                    .is_some_and(|parent| parent.flags.contains(SlotFlags::IN_TEARDOWN))
        })
    }

    /// Ages the slot the next insert takes to the last count an id can carry, so a test reaches
    /// exhaustion without `Count::LAST` removals. `false` when no slot is free. The seal returns
    /// spent (ADR-0565 §2).
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn age_free_head(&mut self) -> bool {
        let Some(head) = self.free_head else {
            return false;
        };
        self.ledger
            .seed_count(head, flui_foundation::generation::Count::LAST);
        true
    }

    /// Takes the exclusive borrow for a layout walk.
    pub(super) fn lease(&mut self) -> TreeLease<'_> {
        TreeLease {
            slots: &self.slots,
            ledger: &self.ledger,
        }
    }
}

/// A layout walk's access to the render tree: resolves ids and hands out nodes one at a time,
/// with no per-walk collection of the subtree. See the module docs for the invariants.
pub(crate) struct TreeLease<'a> {
    slots: &'a PagedVec<Slot>,
    /// The slab's ledger, whose seal each resolve of the walk compares against.
    ledger: &'a Ledger,
}

/// Why [`TreeLease::enter`] lent no node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EnterRefusal {
    /// The id is stale, its slot vacant or retired, or it never existed.
    Missing,
    /// The node is entered up the call stack: only a cyclic child link reaches it again.
    InFlight,
}

impl<'tree> TreeLease<'tree> {
    /// The slot `id`'s node occupies, or `None` for a stale id. Answers from the header's
    /// occupant, never the state, which an entry up the stack may hold.
    #[inline]
    fn slot(&self, id: RenderId) -> Option<&'tree Slot> {
        self.slots
            .get(id.index() as usize)
            .filter(|slot| holds(slot, self.ledger, id))
    }

    /// The parent of a current id, from its header. Reads no node, so it is sound while the node
    /// (or any other) is entered.
    pub(crate) fn parent(&self, id: RenderId) -> Option<RenderId> {
        self.slot(id)?.parent.get()
    }

    /// Enters `id`: sets its in-flight bit and lends its node until the entry drops.
    ///
    /// A slot already in flight is refused with [`EnterRefusal::InFlight`] before its state is
    /// read, since the entry up the stack may hold its `&mut RenderNode`. A stale id, or a slot
    /// that holds no node, is [`EnterRefusal::Missing`] and leaves the bit as it found it.
    #[inline]
    pub(crate) fn enter(&self, id: RenderId) -> Result<EnteredNode<'_, 'tree>, EnterRefusal> {
        let slot = self.slot(id).ok_or(EnterRefusal::Missing)?;
        if slot.flags.set(SlotFlags::IN_FLIGHT, true) {
            return Err(EnterRefusal::InFlight);
        }
        // SAFETY: nothing but an entry reaches a state while the lease holds the slab (invariant 1).
        // The bit was clear and is now set, so no entry of this slot is
        // live and no reference into its state exists (invariant 2); the `&mut` to the payload
        // taken here becomes the entry's pointer at once.
        let node = unsafe {
            match *slot.state.get() {
                SlotState::Occupied(ref mut node) => Some(NonNull::from(node)),
                SlotState::Vacant { .. } | SlotState::Retired => None,
            }
        };
        let Some(node) = node else {
            let _ = slot.flags.set(SlotFlags::IN_FLIGHT, false);
            return Err(EnterRefusal::Missing);
        };
        Ok(EnteredNode {
            _lease: PhantomData,
            id,
            slot,
            node,
        })
    }

    /// Slots in the slab: an upper bound on how many nodes a walk can reach.
    pub(crate) fn capacity(&self) -> usize {
        self.slots.len()
    }
}

/// One node entered through a [`TreeLease`]: its slot's in-flight bit is set while this value
/// lives, and the node is reachable only through it. Dropping it clears the bit, on unwind too.
pub(crate) struct EnteredNode<'lease, 'tree> {
    /// The entry lives no longer than the borrow of the lease it was made through.
    _lease: PhantomData<&'lease TreeLease<'tree>>,
    id: RenderId,
    /// The entered slot, whose in-flight bit the drop clears.
    slot: &'tree Slot,
    node: NonNull<RenderNode>,
}

impl EnteredNode<'_, '_> {
    /// The id this entry was made for.
    #[inline]
    pub(crate) fn id(&self) -> RenderId {
        self.id
    }

    /// The entered node's parent link, read from the slot this entry holds.
    #[inline]
    pub(crate) fn parent(&self) -> Option<RenderId> {
        self.slot.parent.get()
    }

    /// The entered node, shared for as long as this borrow of the entry.
    #[inline]
    pub(crate) fn node(&self) -> &RenderNode {
        // SAFETY: the pointer came from the lease, whose slab borrow outlives this entry
        // (invariant 1). This entry holds the
        // slot's in-flight bit, so it is the only way to the node (invariant 2), and `&self`
        // excludes the `&mut` that `node_mut` lends.
        unsafe { self.node.as_ref() }
    }

    /// The entered node, exclusive for as long as this borrow of the entry.
    #[inline]
    pub(crate) fn node_mut(&mut self) -> &mut RenderNode {
        // SAFETY: as in `node`; `&mut self` excludes every other reference this entry lent.
        unsafe { self.node.as_mut() }
    }
}

impl Drop for EnteredNode<'_, '_> {
    fn drop(&mut self) {
        // Nothing empties the slot while the lease lives (invariant 1), so the entry clears the bit
        // it set without resolving its id again.
        let _ = self.slot.flags.set(SlotFlags::IN_FLIGHT, false);
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::Leaf;
    use flui_foundation::generation::Count;
    use flui_foundation::geometry::Size;

    use super::*;
    use crate::{context::BoxLayoutContext, parent_data::BoxParentData, traits::RenderBox};

    #[derive(Debug, Default)]
    struct LeafStub;
    impl flui_foundation::inspect::Inspect for LeafStub {
        fn kind(&self) -> &'static str {
            "LeafStub"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for LeafStub {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(
            &mut self,
            _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(Size::new(10.0, 10.0))
        }
        fn paint(&self, _ctx: &mut crate::context::PaintContext<'_, Leaf>) {}
    }

    fn slab() -> NodeSlab {
        NodeSlab::on(Ledger::lease().expect("BUG: a unit test leases one seal"))
    }

    fn node() -> RenderNode {
        RenderNode::new_box(Box::new(LeafStub))
    }

    #[test]
    fn lease_refuses_a_double_enter_and_slots_are_reused() {
        let mut slab = slab();
        let a = slab.insert(node());
        let b = slab.insert(node());
        assert_eq!(slab.len(), 2);
        assert!(slab.remove(a).is_some());
        assert!(slab.remove(a).is_none(), "a stale id removes nothing");
        let reused = slab.insert(node());
        assert_eq!(
            reused.index(),
            a.index(),
            "the free list hands the slot back"
        );
        assert_ne!(reused, a, "under the next count");
        assert!(
            slab.iter().map(|(id, _)| id).eq([reused, b]),
            "a walk names each live node by the id that reaches it, in the order of the slots"
        );

        let lease = slab.lease();
        assert_eq!(lease.capacity(), 2, "the slots, and no more");
        let entered = lease.enter(b).expect("BUG: b is live");
        assert_eq!(entered.id(), b);
        assert_eq!(
            lease.enter(b).err(),
            Some(EnterRefusal::InFlight),
            "a second enter is refused"
        );
        drop(entered);
        assert!(lease.enter(b).is_ok(), "dropping the entry clears the bit");
        assert_eq!(
            lease.enter(a).err(),
            Some(EnterRefusal::Missing),
            "a stale id names no node"
        );
        let never = RenderId::fixture(99, Count::FIRST);
        assert_eq!(lease.enter(never).err(), Some(EnterRefusal::Missing));
    }

    #[test]
    fn lease_refuses_a_vacant_slot_and_leaves_its_bit_clear() {
        let mut slab = slab();
        let a = slab.insert(node());
        let _ = slab.remove(a);
        // The id the vacant slot's next occupant will carry matches its count.
        let next = slab
            .ledger
            .id_at(a.index())
            .expect("BUG: a vacant slot's count is an id's");

        let lease = slab.lease();
        assert_eq!(lease.enter(next).err(), Some(EnterRefusal::Missing));
        assert_eq!(
            lease.enter(next).err(),
            Some(EnterRefusal::Missing),
            "a refused vacant slot is not left in flight"
        );
    }

    #[test]
    fn lease_reads_the_header_parent_while_a_node_is_borrowed() {
        let mut slab = slab();
        let a = slab.insert(node());
        let b = slab.insert(node());
        slab.set_parent(b, Some(a));

        let lease = slab.lease();
        let mut held = lease.enter(a).expect("BUG: a is live");
        let _live: &mut RenderNode = held.node_mut();
        assert_eq!(lease.parent(b), Some(a));
        assert_eq!(lease.enter(a).err(), Some(EnterRefusal::InFlight));
        drop(held);
    }

    /// The ledger keeps a closed slot's last count, so the last occupant's id still equals
    /// it: only the empty header refuses that id once the slot is retired.
    #[test]
    fn a_slot_closed_at_the_last_count_resolves_its_last_id_nowhere() {
        let mut slab = slab();
        let parent = slab.insert(node());
        let first = slab.insert(node());
        assert!(slab.remove(first).is_some());
        assert!(slab.age_free_head(), "the removal freed a slot");
        let last = slab.insert(node());
        assert_eq!(last.index(), first.index(), "the freed slot is taken again");
        assert_eq!(last.name().count(), Count::LAST);
        slab.set_parent(last, Some(parent));

        assert!(slab.remove(last).is_some(), "the last occupant is removed");
        assert_eq!(
            slab.ledger.id_at(last.index()).map(|id| id.name().count()),
            Some(Count::LAST),
            "the ledger keeps the closed slot's last count"
        );
        assert!(slab.get(last).is_none());
        assert!(!slab.contains(last));
        assert!(slab.get_mut(last).is_none());
        assert!(slab.remove(last).is_none(), "a closed slot removes nothing");
        slab.set_parent(last, Some(parent));
        slab.set_index_in_parent(last, 7);
        assert_eq!(slab.parent(last), None, "a stale id writes no parent");
        assert_eq!(slab.index_in_parent(last), None);

        // A header that still named a parent would answer only through the check of its occupant: the
        // lease must refuse the id from that alone.
        slab.slots[last.index() as usize].parent.set(Some(parent));
        {
            let lease = slab.lease();
            assert_eq!(lease.enter(last).err(), Some(EnterRefusal::Missing));
            assert_eq!(lease.parent(last), None);
        }
        slab.slots[last.index() as usize].parent.set(None);

        let next = slab.insert(node());
        assert_ne!(
            next.index(),
            last.index(),
            "a closed slot is never listed again"
        );
        assert!(
            slab.get(last).is_none(),
            "the last id stays stale after the next insert"
        );
        assert_eq!(slab.len(), 2);
    }

    /// An empty header is 0 and an id of another seal compares above every count, so neither an
    /// id of another owner nor a fixture id, nor an id of the slot at another count, resolves at a
    /// vacant or a retired slot or writes its header (ADR-0565 §2).
    #[test]
    fn an_id_of_another_seal_resolves_at_no_empty_slot() {
        let mut slab = slab();
        let mut other = NodeSlab::on(Ledger::lease().expect("BUG: a unit test leases two seals"));
        let parent = slab.insert(node());
        let vacant = slab.insert(node());
        let retired = slab.insert(node());
        assert!(slab.remove(retired).is_some());
        assert!(slab.age_free_head(), "the removal freed a slot");
        let retired = slab.insert(node());
        assert_eq!(retired.name().count(), Count::LAST);
        assert!(slab.remove(retired).is_some(), "the slot retires");
        assert!(slab.remove(vacant).is_some(), "the slot is vacant");

        for slot in [vacant.index(), retired.index()] {
            let foreign = loop {
                let id = other.insert(node());
                if id.index() == slot {
                    break id;
                }
            };
            let fixture = RenderId::fixture(slot, Count::FIRST);
            let next = slab
                .ledger
                .id_at(slot)
                .expect("BUG: every slot has a count");
            let elsewhere = RenderId::fixture(slot, Count::LAST);
            for id in [foreign, fixture, elsewhere, next, vacant, retired] {
                assert!(slab.get(id).is_none(), "{id} names no node at slot {slot}");
                assert!(slab.get_mut(id).is_none());
                slab.set_parent(id, Some(parent));
                slab.set_index_in_parent(id, 7);
                assert_eq!(
                    slab.parent(id),
                    None,
                    "{id} writes no parent at slot {slot}"
                );
                assert_eq!(slab.index_in_parent(id), None);
                let lease = slab.lease();
                assert_eq!(lease.enter(id).err(), Some(EnterRefusal::Missing));
                assert_eq!(lease.parent(id), None);
            }
            let header = &slab.slots[slot as usize];
            assert_eq!(header.occupant, None, "the empty header stays empty");
            assert_eq!(header.parent.get(), None, "no parent reached the header");
        }

        let next = slab.insert(node());
        assert_eq!(
            next.index(),
            vacant.index(),
            "the vacant slot is taken again"
        );
        assert_eq!(slab.parent(next), None, "its occupant inherits no parent");
    }

    static_assertions::assert_not_impl_any!(EnteredNode<'_, '_>: Send, Sync);
}
