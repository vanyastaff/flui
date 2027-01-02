//! Sealed slot storage for [`ElementTree`](super::ElementTree) (ADR-0636).
//!
//! Each occupied slot holds its occupant's count beside its [`ElementNode`].
//! Resolving an [`ElementId`] checks `u64::from(occupant) ==
//! ledger.count_of(id)`, rejecting stale ids, fixture ids, and ids minted by
//! any other `ElementTree` in one integer compare. A slot removed at
//! [`Count::LAST`](flui_foundation::generation::Count::LAST) transitions to
//! [`Slot::Retired`] and never returns to the free list.

use std::ops::{Index, IndexMut};

use flui_foundation::generation::{
    ArenaSeal, SEALED_SLOT_BITS, SealRefused, SealedGenSlots, SealedRelease, SlotName,
};
use flui_foundation::{ElementId, PagedVec, ViewKey, markers};

use rustc_hash::FxHashMap;

use super::ElementNode;

/// The ledger of the element slab: a count per slot under the owner's seal.
pub(super) type Ledger = SealedGenSlots<markers::Element>;

enum Slot {
    Vacant {
        next_free: Option<u32>,
    },
    Occupied {
        /// The occupant's count, packed with `has_global_key` and the enum discriminant into one
        /// 8-byte header ahead of `node`.
        occupant: u32,
        /// Whether [`ElementSlab::global_keys`] holds a key of the occupant: what every removal
        /// asks, and few elements have one.
        has_global_key: bool,
        node: ElementNode,
    },
    /// Closed at the slot's last count: no node, and never on the free list again.
    Retired,
}

/// Every element takes a slot, so what few of them have lies beside the slots.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<ElementNode>() == 72 && size_of::<Slot>() == 80);

impl Slot {
    fn occupied_by(id: ElementId, node: ElementNode) -> Self {
        Self::Occupied {
            occupant: id.name().count().get(),
            has_global_key: false,
            node,
        }
    }
}

#[inline]
fn holds(slot: &Slot, ledger: &Ledger, id: ElementId) -> bool {
    matches!(
        slot,
        Slot::Occupied { occupant, .. } if u64::from(*occupant) == ledger.count_of(id)
    )
}

/// Paged, sealed slot storage for [`ElementNode`]s.
///
/// `slots` is declared before `ledger` so nodes drop while the seal is still leased.
pub(super) struct ElementSlab {
    slots: PagedVec<Slot>,
    /// The `GlobalKey` each element that has one is registered under, by its slot. By value and not
    /// by hash: the registry resolves a key by identity (`ViewKey::key_eq`), so a hash alone could
    /// unregister another element's key.
    global_keys: FxHashMap<usize, Box<dyn ViewKey>>,
    ledger: Ledger,
    free_head: Option<u32>,
    len: usize,
    removals: u64,
}

impl ElementSlab {
    /// Creates an empty slab with a freshly leased seal from `ELEMENT_SEALS`.
    pub(super) fn try_new() -> Result<Self, SealRefused> {
        Ok(Self {
            slots: PagedVec::new(),
            global_keys: FxHashMap::default(),
            ledger: Ledger::lease()?,
            free_head: None,
            len: 0,
            removals: 0,
        })
    }

    pub(super) const fn len(&self) -> usize {
        self.len
    }

    pub(super) const fn removals(&self) -> u64 {
        self.removals
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The seal leased for this slab's ids (ADR-0636).
    #[inline]
    pub(super) const fn seal(&self) -> ArenaSeal {
        self.ledger.arena_seal()
    }

    /// Resolves `id` to its live 0-based slot index, rejecting stale ids,
    /// fixture ids, and ids from any other `ElementTree`.
    #[inline]
    pub(super) fn resolve(&self, id: ElementId) -> Option<usize> {
        let index = id.index() as usize;
        let slot = self.slots.get(index)?;
        holds(slot, &self.ledger, id).then_some(index)
    }

    /// Resolves an external [`SlotName`] back to this tree's live sealed [`ElementId`].
    pub(super) fn named(&self, name: SlotName) -> Option<ElementId> {
        let id = self.ledger.named(name)?;
        self.resolve(id).map(|_| id)
    }

    #[inline]
    pub(super) fn get(&self, index: usize) -> Option<&ElementNode> {
        match self.slots.get(index)? {
            Slot::Occupied { node, .. } => Some(node),
            Slot::Vacant { .. } | Slot::Retired => None,
        }
    }

    #[inline]
    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut ElementNode> {
        match self.slots.get_mut(index)? {
            Slot::Occupied { node, .. } => Some(node),
            Slot::Vacant { .. } | Slot::Retired => None,
        }
    }

    /// The `GlobalKey` the element of the live slot `index` is registered under.
    #[inline]
    pub(super) fn global_key(&self, index: usize) -> Option<&dyn ViewKey> {
        match self.slots.get(index)? {
            Slot::Occupied {
                has_global_key: true,
                ..
            } => self.global_keys.get(&index).map(|key| &**key),
            _ => None,
        }
    }

    /// Notes that the element of the live slot `index` is registered under `key`.
    pub(super) fn set_global_key(&mut self, index: usize, key: Box<dyn ViewKey>) {
        let replaced = self.global_keys.insert(index, key);
        if let Slot::Occupied { has_global_key, .. } = &mut self.slots[index] {
            *has_global_key = true;
        } else {
            unreachable!("BUG: global key registered on a slot that is not occupied");
        }
        drop(replaced);
    }

    /// Takes the key of the live slot `index`, to be unregistered.
    pub(super) fn take_global_key(&mut self, index: usize) -> Option<Box<dyn ViewKey>> {
        let Slot::Occupied { has_global_key, .. } = self.slots.get_mut(index)? else {
            return None;
        };
        if !std::mem::take(has_global_key) {
            return None;
        }
        self.global_keys.remove(&index)
    }

    /// Inserts `node` into the first free slot or a fresh slot and returns its
    /// `(slot_index, sealed_id)`.
    pub(super) fn insert(&mut self, node: ElementNode) -> (usize, ElementId) {
        let (index, id) = if let Some(head) = self.free_head {
            let id = self
                .ledger
                .id_at(head)
                .expect("BUG: the ledger carries a count for every slot");
            let slot = &mut self.slots[head as usize];
            let Slot::Vacant { next_free } = *slot else {
                unreachable!("BUG: the free list names a slot that is not vacant");
            };
            *slot = Slot::occupied_by(id, node);
            self.free_head = next_free;
            (head as usize, id)
        } else {
            let id = self.ledger.mint_fresh().unwrap_or_else(|_| {
                panic!(
                    "an element tree holds at most 2^{SEALED_SLOT_BITS} slots (ADR-0636); \
                     slot {} is past it",
                    self.slots.len()
                )
            });
            let index = self.slots.len();
            self.slots.push(Slot::occupied_by(id, node));
            debug_assert_eq!(
                self.ledger.slot_count(),
                self.slots.len(),
                "BUG: the ledger grows with the slots"
            );
            (index, id)
        };
        self.len += 1;
        (index, id)
    }

    /// Preflights a slot release: returns `Some(release)` when the slot has a
    /// next count, or `None` when the slot is at `Count::LAST` and will retire.
    pub(super) fn peek_release(&self, index: usize) -> Option<SealedRelease> {
        let slot = u32::try_from(index).expect("BUG: live element slot fits in u32");
        self.ledger.peek(slot)
    }

    /// Vacates the live slot `index` and returns its node. Commits `release`
    /// and recycles the slot when `Some`, or retires the slot permanently when
    /// `None` (`Count::LAST`).
    pub(super) fn vacate(&mut self, index: usize, release: Option<SealedRelease>) -> ElementNode {
        let next_slot = if let Some(release) = release {
            self.ledger.commit(release);
            let slot_u32 = u32::try_from(index).expect("BUG: live element slot fits in u32");
            let prev_head = self.free_head;
            self.free_head = Some(slot_u32);
            Slot::Vacant {
                next_free: prev_head,
            }
        } else {
            Slot::Retired
        };
        let old = std::mem::replace(&mut self.slots[index], next_slot);
        self.len -= 1;
        self.removals += 1;
        match old {
            Slot::Occupied {
                has_global_key,
                node,
                ..
            } => {
                debug_assert!(
                    !has_global_key,
                    "BUG: an element leaves once its key is unregistered"
                );
                node
            }
            Slot::Vacant { .. } | Slot::Retired => {
                unreachable!("BUG: the slot of a live element holds it")
            }
        }
    }

    /// Iterates `(ElementId, &ElementNode)` for every live occupant.
    pub(super) fn iter(&self) -> impl Iterator<Item = (ElementId, &ElementNode)> + '_ {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            if let Slot::Occupied { node, .. } = slot {
                let slot_u32 = u32::try_from(index).expect("BUG: live slot fits in u32");
                let id = self
                    .ledger
                    .id_at(slot_u32)
                    .expect("BUG: the ledger carries a count for every slot");
                Some((id, node))
            } else {
                None
            }
        })
    }

    #[cfg(test)]
    pub(super) fn seed_count_for_test(
        &mut self,
        id: ElementId,
        count: flui_foundation::generation::Count,
    ) -> ElementId {
        let index = self
            .resolve(id)
            .expect("test helper expects a live ElementId");
        let slot_u32 = u32::try_from(index).expect("BUG: live slot fits in u32");
        self.ledger.seed_count(slot_u32, count);
        let new_id = self
            .ledger
            .id_at(slot_u32)
            .expect("BUG: seeded slot has an id");
        if let Slot::Occupied { occupant, .. } = &mut self.slots[index] {
            *occupant = new_id.name().count().get();
        }
        new_id
    }
}

impl Index<usize> for ElementSlab {
    type Output = ElementNode;

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index)
            .expect("BUG: indexed ElementSlab slot is not occupied")
    }
}

impl IndexMut<usize> for ElementSlab {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        self.get_mut(index)
            .expect("BUG: indexed ElementSlab slot is not occupied")
    }
}
