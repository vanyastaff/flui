//! Slot storage for the render tree, with a lease for the layout walk.
//!
//! A [`NodeSlab`] is a `Vec` of slots with a free list and a [`SealedGenSlots`] ledger beside it,
//! and the only place that mints a [`RenderId`] or empties a slot. Each slot has a header (an
//! occupancy bit, an in-flight bit, the parent link and where it last sat among its siblings, all
//! outside the `UnsafeCell`) and a state: vacant, occupied by a [`RenderNode`], or retired. The
//! layout walk takes one [`TreeLease`] and enters slots one at a time as it reaches them, instead
//! of borrowing every node of the dirty subtree up front; an [`EnteredNode`] is the walk's only
//! way to a node.
//!
//! # Counts and the seal
//!
//! The ledger holds each slot's count (ADR-0313, ADR-0548): its occupant's, or, while the slot is
//! vacant, the one its next id will carry, and the seal the slab's owner leased. Emptying a slot
//! commits the ledger's step, so every id of the old occupant goes stale. A slot at
//! [`Count::LAST`] has no step: its removal closes it ([`SlotState::Retired`]), the ledger keeps
//! `LAST` for it, and it never returns to the free list. A closed slot's ledger entry still equals
//! its last occupant's ids, so the count alone cannot tell that occupant from its absence; the
//! header's occupancy bit does. An id names a node exactly while its slot is occupied and the
//! ledger carries the id's seal and count for it, and that pair is the whole check a lease makes:
//! an id of another owner carries another seal, and a fixture id seal 0, so neither names a node.
//!
//! # Lease invariants
//!
//! 1. A lease holds the slab's exclusive borrow for its whole life, so nothing inserts, removes or
//!    reallocates while it exists, every slot pointer stays valid, and neither the ledger nor an
//!    occupancy bit changes. The lease reads the ledger through a shared borrow split from that
//!    exclusive one.
//! 2. Every slot pointer derives from the one base pointer taken from `Vec::as_mut_ptr`, so each
//!    carries whole-allocation provenance.
//! 3. A reference into a slot's node exists only through an [`EnteredNode`]. [`TreeLease::enter`]
//!    makes one only after setting the slot's in-flight bit and refuses a slot whose bit is set,
//!    and the entry clears the bit when it drops, so at most one entry, and through it at most
//!    one `&mut RenderNode`, is live per slot.
//! 4. The headers are read and written through field projections of the raw slot pointer, never
//!    through a reference to the whole slot, so reading the header of a slot whose node is borrowed
//!    up the call stack touches no memory that borrow covers.
//!
//! [`Count::LAST`]: flui_foundation::generation::Count::LAST

#![expect(
    unsafe_code,
    reason = "slots are `UnsafeCell`s reached through raw pointers under the invariants in the module docs"
)]

use std::cell::{Cell, UnsafeCell};
use std::marker::PhantomData;
use std::ptr::NonNull;

use flui_foundation::generation::{SealedGenSlots, SlotName};
use flui_foundation::{RenderId, markers};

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
    /// Closed at the slot's last generation: no node, and never on the free list again.
    Retired,
}

struct Slot {
    /// Whether the state is [`SlotState::Occupied`], readable while the state is borrowed. Set at
    /// insert and cleared at vacate, through `&mut NodeSlab` alone.
    occupied: bool,
    /// Set while an [`EnteredNode`] of the slot lives.
    in_flight: Cell<bool>,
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
    state: UnsafeCell<SlotState>,
}

/// Whether `id` names the node of a slot whose occupancy bit is `occupied`: the slot holds a node
/// and the ledger carries the id's seal and count for it. The one check every resolve makes.
#[inline]
fn names_occupant(occupied: bool, ledger: &Ledger, id: RenderId) -> bool {
    if occupied && ledger.carries(id) {
        return true;
    }
    #[cfg(any(test, feature = "testing"))]
    if occupied {
        refuse_a_fixture_that_names_an_occupant(ledger, id);
    }
    false
}

/// Panics when `id` is a fixture id (seal 0) whose slot is occupied at the id's count: the test
/// meant that node and holds an id its tree did not mint (ADR-0548 §2). Only a testing build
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
         `RenderId::fixture` (ADR-0548 §2)",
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
/// still leased (ADR-0548 §2).
pub(super) struct NodeSlab {
    slots: Vec<Slot>,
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
    pub(super) fn with_capacity(capacity: usize, ledger: Ledger) -> Self {
        Self {
            slots: Vec::with_capacity(capacity),
            ledger,
            free_head: None,
            len: 0,
        }
    }

    /// The id `name` names here: its slot is occupied and carries its count (ADR-0548 §4).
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
            .filter(|slot| names_occupant(slot.occupied, &self.ledger, id))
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

    pub(super) fn get_mut(&mut self, id: RenderId) -> Option<&mut RenderNode> {
        let Self { slots, ledger, .. } = self;
        let slot = slots
            .get_mut(id.index() as usize)
            .filter(|slot| names_occupant(slot.occupied, ledger, id))?;
        match slot.state.get_mut() {
            SlotState::Occupied(node) => Some(node),
            SlotState::Vacant { .. } | SlotState::Retired => None,
        }
    }

    /// Stores `node` in the first free slot, or a new one, and mints its id. A listed slot's
    /// count was stepped when it was emptied; a new slot's is the ledger's fresh first.
    pub(super) fn insert(&mut self, node: RenderNode) -> RenderId {
        let index = if let Some(head) = self.free_head {
            let slot = &mut self.slots[head as usize];
            let SlotState::Vacant { next_free } = *slot.state.get_mut() else {
                unreachable!("BUG: the free list names a slot that is not vacant");
            };
            *slot.state.get_mut() = SlotState::Occupied(node);
            slot.occupied = true;
            self.free_head = next_free;
            head as usize
        } else {
            let index = self.slots.len();
            // Minted before the slot is pushed: a refusal leaves the slab as it was.
            self.ledger.mint_fresh().unwrap_or_else(|_| {
                panic!(
                    "a render tree holds at most 2^{} slots (ADR-0548 §1); slot {index} is past it",
                    flui_foundation::generation::SEALED_SLOT_BITS
                )
            });
            self.slots.push(Slot {
                occupied: true,
                in_flight: Cell::new(false),
                parent: Cell::new(None),
                index_in_parent: Cell::new(0),
                state: UnsafeCell::new(SlotState::Occupied(node)),
            });
            debug_assert_eq!(
                self.ledger.slot_count(),
                self.slots.len(),
                "BUG: the ledger grows with the slots"
            );
            index
        };
        self.len += 1;
        id_at(index, &self.ledger)
    }

    /// Empties the slot `id`'s node occupies and returns what is left of it, which the caller
    /// drops after its own bookkeeping. `None` for a stale id.
    pub(super) fn remove(&mut self, id: RenderId) -> Option<RemovedNode> {
        self.resolve(id)?;
        self.vacate(id.index() as usize)
    }

    /// Takes every node out, leaving each slot vacant under its next generation or retired, and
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
    /// ledger has no step past its generation. The step is peeked before the first write and its
    /// commit cannot fail, so the slot, the ledger and the free list are consistent on every exit.
    fn vacate(&mut self, index: usize) -> Option<RemovedNode> {
        let slot = self.slots.get_mut(index)?;
        let SlotState::Occupied(node) = slot.state.get_mut() else {
            return None;
        };
        debug_assert!(
            slot.occupied,
            "BUG: an occupied state has its occupancy bit set"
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
        slot.occupied = false;
        slot.parent.set(None);
        slot.in_flight.set(false);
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

    /// Ages the slot the next insert takes to the last count an id can carry, so a test
    /// reaches exhaustion without `Count::LAST` removals. `false` when no slot is free. The seal
    /// returns spent (ADR-0548 §2).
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
        let Self { slots, ledger, .. } = self;
        TreeLease {
            base: slots.as_mut_ptr(),
            len: slots.len(),
            ledger,
            _slab: PhantomData,
        }
    }
}

/// A layout walk's access to the render tree: resolves ids and hands out nodes one at a time,
/// with no per-walk collection of the subtree. See the module docs for the invariants.
pub(crate) struct TreeLease<'a> {
    base: *mut Slot,
    len: usize,
    /// The slab's ledger, borrowed beside `base` from the lease's exclusive borrow of the slab.
    ledger: &'a Ledger,
    _slab: PhantomData<&'a mut NodeSlab>,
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
    /// occupancy bit and the ledger, never the state, which an entry up the stack may hold.
    #[inline]
    fn slot(&self, id: RenderId) -> Option<*mut Slot> {
        let index = id.index() as usize;
        if index >= self.len {
            return None;
        }
        // SAFETY: `index < len` keeps the offset inside the allocation `base` came from
        // (invariants 1 and 2).
        let slot = unsafe { self.base.add(index) };
        // SAFETY: a field projection of a slot inside the leased allocation; the occupancy bit is
        // a header outside the `UnsafeCell` (invariant 4) and nothing writes it while the lease
        // lives (invariant 1).
        let occupied = unsafe { (*slot).occupied };
        names_occupant(occupied, self.ledger, id).then_some(slot)
    }

    /// The in-flight bit of a slot [`Self::slot`] resolved.
    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "the borrow of the lease is what bounds the header borrow (invariant 1)"
    )]
    fn in_flight(&self, slot: *mut Slot) -> &Cell<bool> {
        // SAFETY: a header field projection of a slot inside the leased allocation (invariant 4),
        // which stays in place for as long as this borrow of the lease (invariant 1).
        unsafe { &(*slot).in_flight }
    }

    /// The parent of a current id, from its header. Reads no node, so it is sound while the node
    /// (or any other) is entered.
    pub(crate) fn parent(&self, id: RenderId) -> Option<RenderId> {
        let slot = self.slot(id)?;
        // SAFETY: a header field projection (invariant 4).
        unsafe { (*slot).parent.get() }
    }

    /// Enters `id`: sets its in-flight bit and lends its node until the entry drops.
    ///
    /// A slot already in flight is refused with [`EnterRefusal::InFlight`] before its state is
    /// read, since the entry up the stack may hold its `&mut RenderNode`. A stale id, or a slot
    /// that holds no node, is [`EnterRefusal::Missing`] and leaves the bit as it found it.
    #[inline]
    pub(crate) fn enter(&self, id: RenderId) -> Result<EnteredNode<'_, 'tree>, EnterRefusal> {
        let slot = self.slot(id).ok_or(EnterRefusal::Missing)?;
        if self.in_flight(slot).replace(true) {
            return Err(EnterRefusal::InFlight);
        }
        // SAFETY: the state cell is a field projection of a slot inside the leased allocation
        // (invariants 1 and 2). The bit was clear and is now set, so no entry of this slot is
        // live and no reference into its state exists (invariant 3); the `&mut` to the payload
        // taken here becomes the entry's pointer at once.
        let node = unsafe {
            let state = UnsafeCell::raw_get(&raw const (*slot).state);
            match *state {
                SlotState::Occupied(ref mut node) => Some(NonNull::from(node)),
                SlotState::Vacant { .. } | SlotState::Retired => None,
            }
        };
        let Some(node) = node else {
            self.in_flight(slot).set(false);
            return Err(EnterRefusal::Missing);
        };
        Ok(EnteredNode {
            lease: self,
            id,
            slot,
            node,
        })
    }

    /// Slots in the slab: an upper bound on how many nodes a walk can reach.
    pub(crate) fn capacity(&self) -> usize {
        self.len
    }
}

/// One node entered through a [`TreeLease`]: its slot's in-flight bit is set while this value
/// lives, and the node is reachable only through it. Dropping it clears the bit, on unwind too.
pub(crate) struct EnteredNode<'lease, 'tree> {
    lease: &'lease TreeLease<'tree>,
    id: RenderId,
    /// The entered slot, whose in-flight bit the drop clears.
    slot: *mut Slot,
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
        // SAFETY: the slot pointer stays valid while the lease lives (invariant 1), and this
        // reads a header field through its own projection (invariant 4), apart from the node.
        unsafe { (*self.slot).parent.get() }
    }

    /// The entered node, shared for as long as this borrow of the entry.
    #[inline]
    pub(crate) fn node(&self) -> &RenderNode {
        // SAFETY: the pointer came from the lease, whose slab borrow outlives this entry
        // (invariant 1), with the allocation's provenance (invariant 2). This entry holds the
        // slot's in-flight bit, so it is the only way to the node (invariant 3), and `&self`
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
        // The slot pointer stays valid while the lease lives (invariant 1) and nothing empties the
        // slot meanwhile, so the entry clears the bit it set without resolving its id again.
        self.lease.in_flight(self.slot).set(false);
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
        NodeSlab::with_capacity(
            0,
            Ledger::lease().expect("BUG: a unit test leases one seal"),
        )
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

        let lease = slab.lease();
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
    /// it: only the occupancy bit refuses that id once the slot is retired.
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

        // A header that still named a parent would answer only through the occupancy check: the
        // lease must refuse the id from the header bit and the ledger alone.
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

    static_assertions::assert_not_impl_any!(EnteredNode<'_, '_>: Send, Sync);
}
