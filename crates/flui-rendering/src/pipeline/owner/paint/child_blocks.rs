//! Runs of hidden children a repaint of a long parent steps over in one test (ADR-0490 §5).
//!
//! The children of a parent with more than [`BLOCK`] of them fall into blocks of that many
//! neighbours. A block holds the union of the reaches the last paint of the parent learned of its
//! children, so where the clips hide the union they hide each child, and the walk answers for all of
//! them at once what it would have answered for each by the reach kept of it.
//!
//! A block is a copy of the kept reaches of its children and of the places the parent's layout gave
//! them. It is read only while both hold:
//!
//! - the places, by the parent's layout generation, which every layout of it advances;
//! - the reaches, by the marks that pass through the parent: a mark for paint of anything a child
//!   holds flags the parent too, and what forgets the reach of a child forgets the reaches of all
//!   above it. A parent neither has reached asks its children nothing. Any other has the block ask
//!   each child whether its own reach still stands.

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;

use super::super::eviction::evict_records;
use super::reach::{Cull, Reach, Walked};

/// How many neighbours a block covers: as many as a block of the scene's walk does
/// (`flui-layer`, `scene/siblings.rs`).
pub(super) const BLOCK: usize = 16;

/// How far outside a clip a block moved since it was learned has to lie to be stepped over, in the
/// units of the content. The places its children would be asked at are sums of the same terms in
/// another order, which below [`FARTHEST`] differ by less than this: a child the clip only touches
/// is asked itself.
const ROUNDING: f64 = 1.0 / 1024.0;

/// The largest coordinate [`ROUNDING`] covers: an `f64` steps by 2⁻²⁰ there.
const FARTHEST: f64 = 4_294_967_296.0;

/// What a paint of a parent learned of [`BLOCK`] neighbours, or of the fewer at the end.
#[derive(Clone, Copy, Debug)]
struct Block {
    /// Where the parent was painted.
    origin: Offset,
    /// The union of the reaches kept of the children, under a parent painted at `origin`:
    /// [`Reach::Nothing`] or [`Reach::Within`].
    reach: Reach,
    /// Whether a measure answers for each of them.
    measurable: bool,
}

/// The blocks of one parent.
#[derive(Debug, Default)]
pub(super) struct ChildBlocks {
    /// How many children the parent had, and the layout that placed them.
    children: usize,
    layout: u64,
    /// Whether the parent holds for every child in a block a reach nothing was marked or forgotten
    /// under since.
    settled: bool,
    /// `None` for a block one of whose children has no kept reach, or was not walked in its turn.
    blocks: Vec<Option<Block>>,
    /// The block being walked and the slot that comes next in it.
    walking: Option<(Block, usize)>,
}

/// What the blocks say of one of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BlockLook {
    /// The clips hide all of it: what a walk of its children would learn together, once each is
    /// known to hold the reach kept of it when `ask` is set.
    Hidden { walked: Walked, ask: bool },
    /// Its children are looked at one by one.
    Each,
}

impl ChildBlocks {
    /// The slots of the block that starts at `slot`, where one does and `slots` holds all of it.
    pub(super) fn starting_at(
        &self,
        slot: usize,
        slots: &std::ops::Range<usize>,
    ) -> Option<std::ops::Range<usize>> {
        let end = slot.saturating_add(BLOCK).min(self.children);
        (slot.is_multiple_of(BLOCK) && slot < end && end <= slots.end).then_some(slot..end)
    }

    /// What is known of the block that starts at `slot`, of a parent painted at `origin`
    /// under `cull`.
    pub(super) fn look(&self, slot: usize, origin: Offset, cull: Cull) -> BlockLook {
        let Some(Some(block)) = self.blocks.get(slot / BLOCK) else {
            return BlockLook::Each;
        };
        let moved = origin - block.origin;
        let reach = block.reach.moved_by(moved);
        let near = if moved == Offset::ZERO {
            reach
        } else {
            reach.grown(ROUNDING)
        };
        let measured_by_f64 = match near {
            Reach::Within(rect) => [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
                .iter()
                .all(|edge| edge.abs() <= FARTHEST),
            _ => true,
        };
        if !measured_by_f64 || !near.hidden_by(cull) {
            return BlockLook::Each;
        }
        BlockLook::Hidden {
            walked: Walked {
                reach,
                shown: None,
                measurable: block.measurable,
            },
            ask: !self.settled,
        }
    }

    /// Notes that the walk came to the child in `slot` by itself, under a parent painted at
    /// `origin`. What its block held is of the walk before, and it holds again once
    /// [`Self::learn`] was told of each of its children in turn.
    pub(super) fn come_to(&mut self, slot: usize, origin: Offset) {
        if let Some(held) = self.blocks.get_mut(slot / BLOCK) {
            *held = None;
        }
        if slot.is_multiple_of(BLOCK) {
            let empty = Block {
                origin,
                reach: Reach::Nothing,
                measurable: true,
            };
            self.walking = Some((empty, slot));
        } else {
            self.walking = self.walking.filter(|&(_, next)| next == slot);
        }
    }

    /// Adds `walked`, what the walk learned of the child in `slot` it just came to and the reach
    /// cache keeps.
    pub(super) fn learn(&mut self, slot: usize, walked: Walked) {
        let Some((block, next)) = &mut self.walking else {
            return;
        };
        block.reach.add(walked.reach);
        block.measurable &= walked.measurable;
        *next += 1;
        if *next == self.children || next.is_multiple_of(BLOCK) {
            let whole = *block;
            self.walking = None;
            if let Some(held) = self.blocks.get_mut(slot / BLOCK) {
                *held = Some(whole);
            }
        }
    }
}

/// The blocks of the parents that have more than [`BLOCK`] children, kept from paint to paint.
#[derive(Debug, Default)]
pub(super) struct BlockCache {
    parents: FxHashMap<RenderId, ChildBlocks>,
}

impl BlockCache {
    /// Takes the blocks of `parent` for a paint of it, whose layout `layout` placed `children`:
    /// `None` when they are too few for any. `marked` says that the parent owed a paint, for
    /// itself or for something below it.
    ///
    /// Left out until [`Self::put_back`], so a paint that does not finish leaves none.
    pub(super) fn take(
        &mut self,
        parent: RenderId,
        children: usize,
        layout: u64,
        marked: bool,
    ) -> Option<ChildBlocks> {
        if children <= BLOCK {
            return None;
        }
        let mut held = self.parents.get_mut(&parent).map_or_default(std::mem::take);
        if held.children != children || held.layout != layout {
            held.blocks.clear();
            held.blocks.resize(children.div_ceil(BLOCK), None);
            held.children = children;
            held.layout = layout;
        }
        held.settled &= !marked;
        held.walking = None;
        Some(held)
    }

    /// Keeps the blocks a finished paint of `parent` leaves.
    pub(super) fn put_back(&mut self, parent: RenderId, mut blocks: ChildBlocks) {
        blocks.settled = true;
        self.parents.insert(parent, blocks);
    }

    /// Notes that the reach of something below `parent` was forgotten.
    pub(super) fn unsettle(&mut self, parent: RenderId) {
        if !self.parents.is_empty()
            && let Some(blocks) = self.parents.get_mut(&parent)
        {
            blocks.settled = false;
        }
    }

    /// Drops the blocks of `parent`, whose children were walked otherwise than by its paint.
    pub(super) fn forget(&mut self, parent: RenderId) {
        if !self.parents.is_empty() {
            self.parents.remove(&parent);
        }
    }

    /// Drops the blocks of the parents in `removed`, which left the tree.
    pub(super) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(&mut self.parents, removed, |_, _| {});
    }

    pub(super) fn clear(&mut self) {
        self.parents.clear();
    }
}
