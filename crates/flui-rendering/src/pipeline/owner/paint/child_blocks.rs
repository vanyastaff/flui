//! Runs of hidden children a repaint of a long parent steps over in one test (ADR-0490 §5).
//!
//! The children of a parent with more than [`BLOCK`] of them fall into a hierarchy of blocks:
//! [`BLOCK`] neighbours at the finest level, and [`BLOCK`] blocks of the level below at each
//! coarser level while more than one block remains. Each block holds the union of the reaches the
//! last paint of the parent learned of the children it covers, so where the clips hide the union
//! they hide every child under it, and the walk steps over the widest hidden block at once.
//!
//! A block is a copy of the kept reaches of its children and of the places the parent's layout gave
//! them. It is read only while these hold:
//!
//! - the places, by the parent's layout generation, which every layout of it that succeeds advances;
//! - which child is in which slot, by the count of edits of the parent's child list: a layout that
//!   fails commits no generation, and its parent is painted with the list it has now;
//! - the reaches, by the marks that pass through the parent: a change of the parent itself
//!   unsettles every block under it, while a paint mark or a forgotten reach coming from a child
//!   unsettles only the blocks covering that child's slot. An unsettled coarse block falls through
//!   to its finer blocks so clean neighbours are still stepped over without asking their children,
//!   and an unsettled fine block asks its children whether their reaches still stand.

use std::ops::Range;

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::super::eviction::evict_records;
use super::reach::{Cull, Reach, WalkReport};

/// How many neighbours a finest block covers, and how many blocks of a level a block of the next
/// level covers: as many as a block of the scene's walk does (`flui-layer`, `scene/siblings.rs`).
pub(in crate::pipeline) const BLOCK: usize = 16;

/// How far outside a clip a block moved since it was learned has to lie to be stepped over, in the
/// units of the content. The places its children would be asked at are sums of the same terms in
/// another order, which below [`FARTHEST`] differ by less than this: a child the clip only touches
/// is asked itself.
const ROUNDING: f64 = 1.0 / 1024.0;

/// The largest coordinate [`ROUNDING`] covers: an `f64` steps by 2⁻²⁰ there.
const FARTHEST: f64 = 4_294_967_296.0;

/// What a paint of a parent learned of a block of neighbours, or of the fewer at the end.
#[derive(Clone, Copy, Debug)]
struct Block {
    /// Where the parent was painted.
    origin: Offset,
    /// The union of the reaches kept of the children, under a parent painted at `origin`:
    /// [`Reach::Nothing`] or [`Reach::Within`].
    reach: Reach,
    /// Whether a measure answers for each of them.
    measurable: bool,
    /// The [`ChildBlocks::epoch`] in which each of the reaches was known to stand, or `0` when a
    /// child in this block was unsettled individually.
    epoch: u64,
}

/// One level of [`ChildBlocks`]: how many children each block covers, where this level's blocks
/// begin in [`ChildBlocks::blocks`], and how many blocks this level holds.
#[derive(Clone, Copy, Debug)]
struct Level {
    span: usize,
    offset: usize,
    count: usize,
}

/// The blocks of one parent, from finest (`BLOCK`) to coarsest (`BLOCK^k`).
#[derive(Debug)]
pub(super) struct ChildBlocks {
    /// How many children the parent had, how often their list was edited by then, and the layout
    /// that placed them.
    children: usize,
    edits: u32,
    layout: u32,
    /// Total block slots across all levels once allocated.
    total_blocks: usize,
    /// Advances whenever the parent itself is invalidated (`>= 1`). A block of an earlier epoch, or
    /// of epoch `0` from a slot mark, asks its children: a paint of the parent need not come to
    /// every block, so each keeps its own.
    epoch: u64,
    /// Levels from finest (`span == BLOCK`) to coarsest; two inline levels cover up to `4 096`
    /// children without spilling.
    levels: SmallVec<[Level; 2]>,
    /// All levels packed finest-first, left empty until the first finest block is learned so a
    /// parent of repaint boundaries or unlearned children allocates nothing.
    blocks: Vec<Option<Block>>,
    /// The finest block being walked and the slot that comes next in it.
    walking: Option<(Block, usize)>,
}

impl Default for ChildBlocks {
    fn default() -> Self {
        Self {
            children: 0,
            edits: 0,
            layout: 0,
            total_blocks: 0,
            epoch: 1,
            levels: SmallVec::new(),
            blocks: Vec::new(),
            walking: None,
        }
    }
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
    /// Resets the hierarchy to empty blocks over `children` at `(edits, layout)` without
    /// allocating block storage until a block is learned.
    fn reset(&mut self, children: usize, edits: u32, layout: u32) {
        self.levels.clear();
        let mut total = 0;
        let mut covered = children;
        let mut span = 1;
        while covered > BLOCK {
            covered = covered.div_ceil(BLOCK);
            span *= BLOCK;
            self.levels.push(Level {
                span,
                offset: total,
                count: covered,
            });
            total += covered;
        }
        self.total_blocks = total;
        self.blocks.clear();
        self.children = children;
        self.edits = edits;
        self.layout = layout;
        if self.epoch == 0 {
            self.epoch = 1;
        }
    }

    /// The slots of the finest block that starts at `slot`, where one does and `slots` holds all of
    /// it.
    #[cfg(test)]
    pub(super) fn starting_at(&self, slot: usize, slots: &Range<usize>) -> Option<Range<usize>> {
        let end = slot.saturating_add(BLOCK).min(self.children);
        (slot.is_multiple_of(BLOCK) && slot < end && end <= slots.end).then_some(slot..end)
    }

    /// What is known of the finest block that starts at `slot`, of a parent painted at `origin`
    /// under `cull`.
    #[cfg(test)]
    pub(super) fn look(&self, slot: usize, origin: Offset, cull: Cull) -> BlockLook {
        let Some(Some(block)) = self.blocks.get(slot / BLOCK) else {
            return BlockLook::Each;
        };
        self.look_block(block, origin, cull)
    }

    /// The widest hidden block starting at `slots.start` that lies inside `slots`, with what a
    /// walk of its children would learn together and whether its children still have to be asked.
    ///
    /// Coarse levels step over only when settled (`ask == false`); when a child under a coarse
    /// block was unsettled, falling through lets its clean sibling sub-blocks step over without
    /// asking their children.
    pub(super) fn hidden_at(
        &self,
        slots: Range<usize>,
        origin: Offset,
        cull: Cull,
    ) -> Option<(Range<usize>, WalkReport, bool)> {
        let slot = slots.start;
        for (level_index, &Level { span, offset, .. }) in self.levels.iter().enumerate().rev() {
            if !slot.is_multiple_of(span) {
                continue;
            }
            let end = slot.saturating_add(span).min(self.children);
            if slot >= end || end > slots.end {
                continue;
            }
            let Some(Some(block)) = self.blocks.get(offset + slot / span) else {
                continue;
            };
            if level_index > 0 && block.epoch != self.epoch {
                continue;
            }
            if let BlockLook::Hidden { report, ask } = self.look_block(block, origin, cull) {
                return Some((slot..end, report, ask));
            }
        }
        None
    }

    fn look_block(&self, block: &Block, origin: Offset, cull: Cull) -> BlockLook {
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

    /// Notes that each child of the finest block starting at `slot` was asked, and holds its reach.
    pub(super) fn mark_block_current(&mut self, slot: usize) {
        if let Some(Some(block)) = self.blocks.get_mut(slot / BLOCK) {
            block.epoch = self.epoch;
            self.refresh_above(slot);
        }
    }

    /// Notes that the child in `slot` or something below it was marked or had its reach forgotten,
    /// leaving sibling blocks untouched.
    pub(super) fn unsettle_slot(&mut self, slot: usize) {
        if slot >= self.children {
            self.epoch += 1;
            return;
        }
        for &Level { span, offset, .. } in &self.levels {
            if let Some(Some(block)) = self.blocks.get_mut(offset + slot / span) {
                block.epoch = 0;
            }
        }
    }

    /// Notes that the walk came to the child in `slot` by itself, under a parent painted at
    /// `origin`. What its blocks held is of the walk before, and the finest block holds again once
    /// [`Self::learn`] was told of each of its children in turn.
    pub(super) fn come_to(&mut self, slot: usize, origin: Offset) {
        for &Level { span, offset, .. } in &self.levels {
            if let Some(held) = self.blocks.get_mut(offset + slot / span) {
                *held = None;
            }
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

    /// Adds `report`, what the walk learned of the child in `slot` it just came to and the reach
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
            if self.blocks.is_empty() {
                self.blocks.resize(self.total_blocks, None);
            }
            if let Some(held) = self.blocks.get_mut(slot / BLOCK) {
                *held = Some(whole);
                self.refresh_above(slot);
            }
        }
    }

    /// Recomputes the coarse blocks over `slot` whenever every sub-block in a group is present,
    /// settled in the current epoch, and learned at the same parent origin.
    fn refresh_above(&mut self, slot: usize) {
        let mut sub_index = slot / BLOCK;
        for level_index in 1..self.levels.len() {
            let below = self.levels[level_index - 1];
            let current = self.levels[level_index];
            let group = sub_index / BLOCK;
            let start = group * BLOCK;
            let end = (start + BLOCK).min(below.count);
            let subs = &self.blocks[below.offset + start..below.offset + end];
            let combined = subs.last().and_then(|entry| *entry).and_then(|last| {
                if last.epoch != self.epoch {
                    return None;
                }
                let origin = last.origin;
                let mut reach = Reach::Nothing;
                let mut measurable = true;
                for entry in subs {
                    let sub = (*entry)?;
                    if sub.epoch != self.epoch || sub.origin != origin {
                        return None;
                    }
                    reach.add(sub.reach);
                    measurable &= sub.measurable;
                }
                Some(Block {
                    origin,
                    reach,
                    measurable,
                    epoch: self.epoch,
                })
            });
            self.blocks[current.offset + group] = combined;
            if combined.is_none() {
                let mut upper_group = group;
                for &upper in &self.levels[level_index + 1..] {
                    upper_group /= BLOCK;
                    if let Some(held) = self.blocks.get_mut(upper.offset + upper_group) {
                        *held = None;
                    }
                }
                break;
            }
            sub_index = group;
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
            held.reset(children, edits, layout);
        }
        held.walking = None;
        Some(held)
    }

    /// Keeps the blocks a finished paint of `parent` leaves, dropping an empty shell when no block
    /// was learned.
    pub(super) fn put_back(&mut self, parent: RenderId, blocks: ChildBlocks) {
        if blocks.blocks.is_empty() {
            self.forget(parent);
        } else {
            self.parents.insert(parent, blocks);
        }
    }

    /// Notes that `parent` itself changed or its whole reach was forgotten, so every block under it
    /// asks its children once.
    pub(super) fn unsettle(&mut self, parent: RenderId) {
        if !self.parents.is_empty()
            && let Some(blocks) = self.parents.get_mut(&parent)
        {
            blocks.epoch += 1;
        }
    }

    /// Notes that the child in `slot` of `parent`, or something below that child, was marked or had
    /// its reach forgotten.
    pub(super) fn unsettle_slot(&mut self, parent: RenderId, slot: usize) {
        if !self.parents.is_empty()
            && let Some(blocks) = self.parents.get_mut(&parent)
        {
            blocks.unsettle_slot(slot);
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

    /// A list past sixteen blocks steps over hidden runs of 256 in one check, and unsettling one
    /// child slot breaks only its coarse block so clean neighbours still step over without asking
    /// their children.
    #[test]
    fn coarse_blocks_step_over_runs_of_256_and_slot_unsettling_isolates_one_block() {
        let slots = 0..600;
        let mut cache = painted(600);
        let blocks = cache.take(parent(), 600, EDITS, 1).expect("blocks");

        let collect_steps = |blocks: &ChildBlocks, origin: Offset| -> Vec<(Range<usize>, bool)> {
            let mut stepped = Vec::new();
            let mut next = slots.start;
            while next < slots.end {
                if let Some((range, _, ask)) = blocks.hidden_at(next..slots.end, origin, WINDOW) {
                    next = range.end;
                    stepped.push((range, ask));
                } else {
                    next += 1;
                }
            }
            stepped
        };

        // Rows 0..3 overlap WINDOW (0..50); 16..256 step by 16 (15 blocks), then 256..512 and
        // 512..600 step as two coarse blocks without asking any child.
        let initial = collect_steps(&blocks, Offset::ZERO);
        assert_eq!(initial.first(), Some(&(16..32, false)));
        assert_eq!(
            &initial[15..],
            &[(256..512, false), (512..600, false)],
            "coarse blocks cover 256..512 and 512..600 in two steps"
        );
        cache.put_back(parent(), blocks);

        // Unsettling slot 300 leaves 512..600 as a single settled coarse step and asks only the
        // one fine block 288..304 inside 256..512.
        cache.unsettle_slot(parent(), 300);
        let mut blocks = cache.take(parent(), 600, EDITS, 1).expect("blocks");
        let after_slot_mark = collect_steps(&blocks, Offset::ZERO);
        let asked: Vec<(usize, usize)> = after_slot_mark
            .iter()
            .filter(|(_, ask)| *ask)
            .map(|(range, _)| (range.start, range.end))
            .collect();
        assert_eq!(
            asked,
            [(288, 304)],
            "only the marked slot's fine block asks"
        );
        assert_eq!(
            after_slot_mark.last(),
            Some(&(512..600, false)),
            "the untouched coarse block still steps over in one test"
        );

        // Once 288..304 stands, the coarse block 256..512 is whole and settled again.
        blocks.mark_block_current(288);
        let restored = collect_steps(&blocks, Offset::ZERO);
        assert_eq!(&restored[15..], &[(256..512, false), (512..600, false)]);

        // A parent whose children are never learned (such as repaint boundaries) allocates no
        // block vector and leaves no entry in the cache.
        let mut boundary_only = BlockCache::default();
        let mut unlearned = boundary_only
            .take(parent(), 1_000, EDITS, 1)
            .expect("wide parent");
        for slot in 0..1_000 {
            unlearned.come_to(slot, Offset::ZERO);
        }
        assert_eq!(unlearned.blocks.capacity(), 0);
        boundary_only.put_back(parent(), unlearned);
        assert_eq!(boundary_only.parents.len(), 0);
    }
}
