//! Runs of hidden children a repaint of a long parent steps over in one test (ADR-0490 §5).
//!
//! The children of a parent with more than [`BLOCK`] of them fall into blocks of that many
//! neighbours. A block holds the union of the reaches the last paint of the parent learned of its
//! children, so where the clips hide the union they hide each child, and the walk answers for all of
//! them at once what it would have answered for each by the reach kept of it.
//!
//! A block is a copy of the kept reaches of its children and of the places the parent's layout gave
//! them. It is read only while these hold:
//!
//! - the places, by the parent's layout generation, which every layout of it that succeeds advances;
//! - which child is in which slot, by the count of edits of the parent's child list: a layout that
//!   fails commits no generation, and its parent is painted with the list it has now;
//! - the reaches, by the marks that pass through the parent: a mark for paint of anything a child
//!   holds flags the parent too, and what forgets the reach of a child forgets the reaches of all
//!   above it. A parent neither has reached asks its children nothing. Any other has the block ask
//!   each child whether its own reach still stands.

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;

use super::super::eviction::evict_records;
use super::reach::{Cull, Reach, WalkReport};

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
    /// The [`ChildBlocks::epoch`] in which each of the reaches was known to stand.
    epoch: u64,
}

/// The blocks of one parent.
#[derive(Debug, Default)]
pub(super) struct ChildBlocks {
    /// How many children the parent had, how often their list was edited by then, and the layout
    /// that placed them.
    children: usize,
    edits: u32,
    layout: u32,
    /// How often a mark or a forgotten reach passed through the parent. A block of an earlier epoch
    /// asks its children: a paint of the parent need not come to every block, so each keeps its own.
    epoch: u64,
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
    Hidden { report: WalkReport, ask: bool },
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
            // The origins too: the places come of them, and may be near where they cancel out.
            Reach::Within(rect) => [rect.min.x, rect.min.y, rect.max.x, rect.max.y]
                .into_iter()
                .chain(
                    [origin, block.origin]
                        .into_iter()
                        .flat_map(|at| [at.dx, at.dy]),
                )
                .all(|coordinate| coordinate.abs() <= FARTHEST),
            Reach::Nothing => true,
            Reach::Unbounded | Reach::Pinned => false,
        };
        if !measured_by_f64 || !near.hidden_by(cull) {
            return BlockLook::Each;
        }
        BlockLook::Hidden {
            report: WalkReport {
                reach,
                shown: None,
                measurable: block.measurable,
                follows_scroll: false,
            },
            ask: block.epoch != self.epoch,
        }
    }

    /// Notes that each child of the block that starts at `slot` was asked, and holds its reach.
    pub(super) fn mark_block_current(&mut self, slot: usize) {
        if let Some(Some(block)) = self.blocks.get_mut(slot / BLOCK) {
            block.epoch = self.epoch;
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
                epoch: self.epoch,
            };
            self.walking = Some((empty, slot));
        } else {
            self.walking = self.walking.filter(|&(_, next)| next == slot);
        }
    }

    /// Adds `walked`, what the walk learned of the child in `slot` it just came to and the reach
    /// cache keeps.
    pub(super) fn learn(&mut self, slot: usize, report: WalkReport) {
        let Some((block, next)) = &mut self.walking else {
            return;
        };
        block.reach.add(report.reach);
        block.measurable &= report.measurable;
        *next += 1;
        if *next == self.children || next.is_multiple_of(BLOCK) {
            let whole = *block;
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
    /// Takes the blocks of `parent` for a paint of it, whose layout `layout` placed `children` of a
    /// list edited `edits` times:
    /// `None` when they are too few for any.
    ///
    /// Left out until [`Self::put_back`], so a paint that does not finish leaves none.
    pub(super) fn take(
        &mut self,
        parent: RenderId,
        children: usize,
        edits: u32,
        layout: u32,
    ) -> Option<ChildBlocks> {
        if children <= BLOCK {
            self.forget(parent);
            return None;
        }
        let mut held = self.parents.get_mut(&parent).map_or_default(std::mem::take);
        if (held.children, held.edits, held.layout) != (children, edits, layout) {
            held.blocks.clear();
            held.blocks.resize(children.div_ceil(BLOCK), None);
            held.children = children;
            held.edits = edits;
            held.layout = layout;
        }
        held.walking = None;
        Some(held)
    }

    /// Keeps the blocks a finished paint of `parent` leaves.
    pub(super) fn put_back(&mut self, parent: RenderId, blocks: ChildBlocks) {
        self.parents.insert(parent, blocks);
    }

    /// Notes that `parent` or something below it was marked, or a reach kept there forgotten.
    pub(super) fn unsettle(&mut self, parent: RenderId) {
        if !self.parents.is_empty()
            && let Some(blocks) = self.parents.get_mut(&parent)
        {
            blocks.epoch += 1;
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

#[cfg(test)]
mod tests {
    use flui_foundation::generation::Count;
    use flui_foundation::geometry::{Point, Rect};

    use super::*;

    /// How often the list of the parent was edited.
    const EDITS: u32 = 40;

    const WINDOW: Cull = Cull::To(Rect::from_min_max(Point::ZERO, Point::new(100.0, 50.0)));

    fn parent() -> RenderId {
        RenderId::fixture(3, Count::FIRST)
    }

    /// A row 100 units wide and 20 tall at `top`.
    fn row(top: f64) -> WalkReport {
        let ink = Rect::from_min_max(Point::new(0.0, top), Point::new(100.0, top + 20.0));
        WalkReport::of(Reach::Within(ink), WINDOW)
    }

    #[expect(clippy::cast_precision_loss, reason = "a few rows")]
    fn top(slot: usize) -> f64 {
        slot as f64 * 20.0
    }

    /// Walks every row of `blocks`, whose parent is painted at `origin`.
    fn walk(blocks: &mut ChildBlocks, origin: Offset) {
        for slot in 0..blocks.children {
            blocks.come_to(slot, origin);
            blocks.learn(slot, row(origin.dy + top(slot)));
        }
    }

    /// A cache that holds what one paint of `children` rows learned.
    fn painted(children: usize) -> BlockCache {
        let mut cache = BlockCache::default();
        let mut blocks = cache
            .take(parent(), children, EDITS, 1)
            .expect("the children fill a block");
        walk(&mut blocks, Offset::ZERO);
        cache.put_back(parent(), blocks);
        cache
    }

    /// The slots a block is stepped over from, and whether it asks its children.
    fn hidden(blocks: &ChildBlocks, origin: Offset) -> Vec<(usize, bool)> {
        let slots = 0..blocks.children;
        slots
            .clone()
            .filter_map(|slot| {
                blocks.starting_at(slot, &slots)?;
                match blocks.look(slot, origin, WINDOW) {
                    BlockLook::Hidden { ask, .. } => Some((slot, ask)),
                    BlockLook::Each => None,
                }
            })
            .collect()
    }

    #[test]
    fn a_parent_of_one_block_or_fewer_holds_none() {
        let mut cache = BlockCache::default();
        assert!(cache.take(parent(), BLOCK, EDITS, 1).is_none());
        assert!(cache.take(parent(), BLOCK + 1, EDITS, 1).is_some());
        let mut shrunk = painted(40);
        assert!(shrunk.take(parent(), BLOCK, EDITS, 1).is_none());
        assert!(
            shrunk.parents.is_empty(),
            "a parent that lost its rows keeps no blocks"
        );
    }

    /// A block answers with the union of its children, and only while the clips hide it.
    #[test]
    fn the_blocks_a_clip_hides_answer_for_their_children_together() {
        let blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        assert_eq!(hidden(&blocks, Offset::ZERO), [(16, false), (32, false)]);
        let BlockLook::Hidden { report, .. } = blocks.look(32, Offset::ZERO, WINDOW) else {
            panic!("the last block lies below the window");
        };
        let ink = Rect::from_min_max(Point::new(0.0, 640.0), Point::new(100.0, 800.0));
        assert_eq!(
            report,
            WalkReport {
                reach: Reach::Within(ink),
                shown: None,
                measurable: true,
                follows_scroll: false,
            },
            "the last block holds the eight rows that remain"
        );
        // Scrolled by 400, the rows of the second block are the ones around the window.
        let scrolled = Offset::new(0.0, -400.0);
        assert_eq!(hidden(&blocks, scrolled), [(0, false), (32, false)]);
        assert_eq!(blocks.look(16, Offset::ZERO, Cull::Open), BlockLook::Each);
    }

    /// A block that moved until it only touches the clip leaves its children to be asked, since the
    /// sums that place them round apart; one that did not move is judged as they are.
    #[test]
    fn a_block_that_moved_against_the_clip_is_not_stepped_over() {
        let blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        let against = Offset::new(0.0, -270.0);
        assert_eq!(blocks.look(16, against, WINDOW), BlockLook::Each);
        let past = Offset::new(0.0, -269.0);
        assert_ne!(blocks.look(16, past, WINDOW), BlockLook::Each);
        let far = Offset::new(0.0, 2.0 * FARTHEST);
        assert_eq!(blocks.look(16, far, WINDOW), BlockLook::Each);
        let touching = Cull::To(Rect::from_min_max(Point::ZERO, Point::new(100.0, 320.0)));
        assert_ne!(blocks.look(16, Offset::ZERO, touching), BlockLook::Each);
    }

    /// A block whose parent stands past the largest coordinate the rounding is good for is not
    /// stepped over once it moved, though its children come out near the clip.
    #[test]
    fn a_block_of_a_parent_too_far_to_measure_is_not_stepped_over() {
        let far = Offset::new(0.0, 2.0 * FARTHEST);
        let mut blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        for slot in 0..40 {
            blocks.come_to(slot, far);
            blocks.learn(slot, row(top(slot)));
        }
        let nearer = Offset::new(0.0, far.dy - 1.0);
        assert_eq!(blocks.look(16, nearer, WINDOW), BlockLook::Each);
    }

    /// What passes through the parent has each block ask its children, once and however many paints
    /// come between that do not come to it.
    #[test]
    fn a_mark_through_the_parent_has_each_block_ask_once() {
        let mut cache = painted(56);
        cache.unsettle(parent());
        let mut blocks = cache.take(parent(), 56, EDITS, 1).expect("blocks");
        let asked = [(16, true), (32, true), (48, true)];
        assert_eq!(hidden(&blocks, Offset::ZERO), asked);
        blocks.mark_block_current(16);
        for slot in 32..48 {
            blocks.come_to(slot, Offset::ZERO);
            blocks.learn(slot, row(top(slot)));
        }
        cache.put_back(parent(), blocks);
        let blocks = cache.take(parent(), 56, EDITS, 1).expect("blocks");
        assert_eq!(
            hidden(&blocks, Offset::ZERO),
            [(16, false), (32, false), (48, true)],
            "the last one was neither asked nor learned again"
        );
    }

    /// Another layout, other children, a measure and a paint that did not end leave
    /// nothing to step over.
    #[test]
    fn blocks_are_read_only_of_the_layout_and_the_paint_that_made_them() {
        let nothing: [(usize, bool); 0] = [];
        let after = |change: fn(&mut BlockCache), children, edits, layout| {
            let mut cache = painted(40);
            change(&mut cache);
            let blocks = cache
                .take(parent(), children, edits, layout)
                .expect("blocks");
            hidden(&blocks, Offset::ZERO)
        };
        assert_eq!(after(|_| {}, 40, EDITS, 1).len(), 2);
        assert_eq!(after(|_| {}, 40, EDITS, 2), nothing);
        assert_eq!(after(|_| {}, 41, EDITS, 1), nothing);
        assert_eq!(after(|_| {}, 40, EDITS + 1, 1), nothing);
        assert_eq!(after(|cache| cache.forget(parent()), 40, EDITS, 1), nothing);
        assert_eq!(after(BlockCache::clear, 40, EDITS, 1), nothing);
        let unfinished = |cache: &mut BlockCache| drop(cache.take(parent(), 40, EDITS, 1));
        assert_eq!(after(unfinished, 40, EDITS, 1), nothing);
    }

    /// A block one of whose children has no kept reach is walked, and so is one whose children the
    /// walk did not come to one after another.
    #[test]
    fn a_block_holds_only_a_whole_run_of_kept_children() {
        let mut blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        // Came to, with nothing learned.
        blocks.come_to(20, Offset::ZERO);
        assert_eq!(hidden(&blocks, Offset::ZERO), [(32, false)]);
        for slot in 16..32 {
            blocks.come_to(slot, Offset::ZERO);
            if slot != 20 {
                blocks.learn(slot, row(top(slot)));
            }
        }
        assert_eq!(hidden(&blocks, Offset::ZERO), [(32, false)]);
        // A row painted twice in place of the last one.
        for slot in (16..31).chain([30]) {
            blocks.come_to(slot, Offset::ZERO);
            blocks.learn(slot, row(top(slot)));
        }
        assert_eq!(hidden(&blocks, Offset::ZERO), [(32, false)]);
        for slot in (16..32).rev() {
            blocks.come_to(slot, Offset::ZERO);
            blocks.learn(slot, row(top(slot)));
        }
        assert_eq!(hidden(&blocks, Offset::ZERO), [(32, false)]);
        for slot in 16..32 {
            blocks.come_to(slot, Offset::ZERO);
            blocks.learn(slot, row(top(slot)).painted_only());
        }
        let BlockLook::Hidden { report, .. } = blocks.look(16, Offset::ZERO, WINDOW) else {
            panic!("every child is known again");
        };
        assert!(!report.measurable, "no measure answers for its children");
    }

    /// A block of children that draw nothing is stepped over wherever its parent stands.
    #[test]
    fn a_block_that_draws_nothing_is_stepped_over() {
        let mut blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        for slot in 0..16 {
            blocks.come_to(slot, Offset::ZERO);
            blocks.learn(slot, WalkReport::of(Reach::Nothing, WINDOW));
        }
        let moved = Offset::new(0.0, 5.0);
        assert_ne!(blocks.look(0, Offset::ZERO, WINDOW), BlockLook::Each);
        assert_ne!(blocks.look(0, moved, WINDOW), BlockLook::Each);
    }

    /// Two paints that each came to a half of a block, from two places, make no whole one.
    #[test]
    fn a_block_is_not_put_together_from_two_paints() {
        let mut cache = painted(40);
        for (half, origin) in [(16..24, Offset::ZERO), (24..32, Offset::new(0.0, 900.0))] {
            let mut blocks = cache.take(parent(), 40, EDITS, 1).expect("blocks");
            for slot in half {
                blocks.come_to(slot, origin);
                blocks.learn(slot, row(origin.dy + top(slot)));
            }
            cache.put_back(parent(), blocks);
        }
        let blocks = cache.take(parent(), 40, EDITS, 1).expect("blocks");
        assert_eq!(hidden(&blocks, Offset::ZERO), [(32, false)]);
    }

    /// Slots that begin or end inside a block leave it to be walked.
    #[test]
    fn a_block_is_stepped_over_from_its_first_slot_to_its_last() {
        let blocks = painted(40).take(parent(), 40, EDITS, 1).expect("blocks");
        assert_eq!(blocks.starting_at(16, &(0..40)), Some(16..32));
        assert_eq!(blocks.starting_at(32, &(0..40)), Some(32..40));
        assert_eq!(blocks.starting_at(17, &(0..40)), None);
        assert_eq!(blocks.starting_at(16, &(16..31)), None);
        let whole = painted(32).take(parent(), 32, EDITS, 1).expect("blocks");
        assert_eq!(whole.starting_at(32, &(0..33)), None);
    }

    #[test]
    fn the_blocks_of_a_parent_that_left_the_tree_go_with_it() {
        let mut cache = painted(40);
        let mut removed = SlotSet::default();
        removed.insert(parent());
        cache.evict(&removed);
        assert!(cache.parents.is_empty());
    }
}
