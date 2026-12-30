//! What runs of a content's slots draw, so that a fold of a long list reads runs and not slots.
//!
//! Its effects and slots from the first slot on, as they stand in the content, fall into blocks of [`BLOCK`], those
//! into blocks of [`BLOCK`] of them, and so on up to one over all. A block whose entries are
//! slots under one parent holds the union of what they draw there; any other holds none, and
//! a fold reads what it covers. A child that changed leaves its finest block stale, and a
//! refresh reads that block and one more on each level.
//!
//! They stand beside the scene, not in its versions: only a parent that was folded for a child
//! that drew back has any ([`RunsBeside`]), and no version copies them.

use smallvec::SmallVec;

use crate::scene::content::{BoundaryContent, Entry, EntryIndex};
use crate::scene::geometry::{Geometry, Scope};
use crate::scene::id::{NodeKey, SceneVersionId};
use crate::scene::siblings::BLOCK;
use crate::scene::version::VersionInner;

/// The fewest effects and slots of a content whose runs are kept. A shorter one is folded in
/// about what a refresh and a fold over runs cost.
const LONG: usize = 4 * BLOCK;

/// How many parents have their runs kept, the last ones folded.
const PARENTS: usize = 8;

/// The runs of one parent's slots.
#[derive(Debug)]
pub(crate) struct SlotRuns {
    node: NodeKey,
    /// How many effects stand before the first slot, among the content's effects and slots: the
    /// blocks start after the effects that hold the whole list, so few of them cut it.
    before: usize,
    /// The blocks of every level, the finest level first; `None` for one that covers an effect
    /// or slots of several parents, which the content alone says.
    blocks: Vec<Option<Scope>>,
    /// How many entries a block of each level covers and where the level starts, finest first.
    levels: SmallVec<[(usize, usize); 4]>,
    /// The finest blocks over a child that changed since they were read, some of them twice.
    stale: Vec<u32>,
    /// How many effects, slots and blocks a fold over the runs reads.
    steps: u64,
}

impl SlotRuns {
    fn new(node: NodeKey) -> Self {
        Self {
            node,
            before: 0,
            blocks: Vec::new(),
            levels: SmallVec::new(),
            stale: Vec::new(),
            steps: 0,
        }
    }

    /// Reads every run of `node`'s slots in `next`.
    fn build(&mut self, node: NodeKey, next: Geometry<'_>) {
        self.node = node;
        self.blocks.clear();
        self.levels.clear();
        self.stale.clear();
        let content = next.record(node).content();
        let structural = content.structural();
        let is_slot = |at: &EntryIndex| matches!(content.entries()[at.get()], Entry::Slot { .. });
        self.before = structural.iter().position(is_slot).unwrap_or(0);
        let entries = structural.len() - self.before;
        let (mut span, mut start, mut covered) = (1, 0, entries);
        while covered > 1 {
            covered = covered.div_ceil(BLOCK);
            span *= BLOCK;
            self.levels.push((span, start));
            start += covered;
        }
        self.blocks.reserve_exact(start);
        let parent = |at: usize| content.entries()[structural[at].get()].parent();
        for (level, &(span, _)) in self.levels.iter().enumerate() {
            for block in 0..entries.div_ceil(span) {
                let run = &structural[self.before..][block * span..];
                let run = &run[..span.min(run.len())];
                // A block of the finest level reads its entries, one above it those it covers.
                let under = if level == 0 { 1 } else { span / BLOCK };
                let first = parent(self.before + block * span);
                let one_parent = (0..run.len())
                    .step_by(under)
                    .all(|at| parent(self.before + block * span + at) == first)
                    && if level == 0 {
                        run.iter().all(is_slot)
                    } else {
                        self.under(level, block, entries).all(|run| run.is_some())
                    };
                self.blocks
                    .push(one_parent.then(|| self.read(content, level, block, next)));
            }
        }
        // Room for the changes of every frame between two folds ([`Self::mark`]).
        self.stale.reserve_exact(2 * entries.div_ceil(BLOCK));
        self.steps = 0;
        let mut at = 0;
        while at < structural.len() {
            at += self.at(at).map_or(1, |(span, _)| span);
            self.steps += 1;
        }
    }

    /// The blocks that the block `block` of a level past the finest covers, of a content with
    /// `entries` effects and slots from the first slot on.
    fn under(
        &self,
        level: usize,
        block: usize,
        entries: usize,
    ) -> impl Iterator<Item = Option<Scope>> + '_ {
        let (span, start) = self.levels[level - 1];
        let first = block * BLOCK;
        let last = (first + BLOCK).min(entries.div_ceil(span));
        self.blocks[start + first..start + last].iter().copied()
    }

    /// What the slots the block `block` of `level` covers draw, all of them under one parent,
    /// read from them or from the blocks between.
    fn read(
        &self,
        content: &BoundaryContent,
        level: usize,
        block: usize,
        next: Geometry<'_>,
    ) -> Scope {
        let entries = &content.structural()[self.before..];
        if level > 0 {
            return self
                .under(level, block, entries.len())
                .flatten()
                .fold(Scope::EMPTY, Scope::join);
        }
        let first = block * BLOCK;
        let mut slots = next.slot_scopes();
        entries[first..(first + BLOCK).min(entries.len())]
            .iter()
            .filter_map(|index| match &content.entries()[index.get()] {
                Entry::Slot { node, .. } => Some(slots.of(node.key())),
                _ => None,
            })
            .fold(Scope::EMPTY, Scope::join)
    }

    /// Notes that `child`, a slot of `content`, draws otherwise.
    fn mark(&mut self, content: &BoundaryContent, child: NodeKey) {
        let slot = content
            .slot_entry(child)
            .expect("BUG: a node's parent names it in a slot");
        let at = content.structural().partition_point(|&index| index < slot) - self.before;
        if self.stale.len() == self.stale.capacity() {
            self.settle();
        }
        self.stale
            .push(u32::try_from(at / BLOCK).expect("BUG: a boundary's entries are indexed by u32"));
    }

    /// Names each stale block once: half the room or less is taken then.
    fn settle(&mut self) {
        self.stale.sort_unstable();
        self.stale.dedup();
    }

    /// Reads the stale blocks and those over them again; `reads` counts the slots read.
    fn refresh(&mut self, next: Geometry<'_>, reads: &mut u64) {
        self.settle();
        let content = next.record(self.node).content();
        let mut stale = std::mem::take(&mut self.stale);
        for level in 0..self.levels.len() {
            let (_, start) = self.levels[level];
            // A block that draws as before leaves the ones over it as they are.
            stale.retain_mut(|block| {
                // u32 to usize widens on every target FLUI builds for.
                let at = *block as usize;
                *block /= BLOCK as u32;
                let Some(before) = self.blocks[start + at] else {
                    return false;
                };
                if level == 0 {
                    *reads += BLOCK as u64;
                }
                let drawn = self.read(content, level, at, next);
                self.blocks[start + at] = Some(drawn);
                drawn != before
            });
            stale.dedup();
        }
        stale.clear();
        self.stale = stale;
    }

    /// The widest run that starts at the effect or slot standing at `at` among the content's:
    /// how many slots it covers and what they draw in the space of their parent.
    pub(crate) fn at(&self, at: usize) -> Option<(usize, Scope)> {
        let at = at.checked_sub(self.before)?;
        self.levels
            .iter()
            .take_while(|(span, _)| at.is_multiple_of(*span))
            .map_while(|&(span, start)| Some((span, self.blocks[start + at / span]?)))
            .last()
    }
}

/// The runs of the parents that were folded last, of one version of the scene.
#[derive(Debug, Default)]
pub(super) struct RunsBeside {
    /// The version they tell of, `None` from the start of a refit until its patch is applied:
    /// what a patch refused or unwound after that leaves tells of no version.
    of: Option<SceneVersionId>,
    /// The parents, the last one folded at the end.
    parents: Vec<SlotRuns>,
}

impl RunsBeside {
    /// Starts the refit of `next`, made from `base`: lets go of what tells of another version
    /// than `base`, and of parents that are gone.
    pub(super) fn start(&mut self, base: &VersionInner, next: &VersionInner) {
        if self.of.take() == Some(base.id) {
            self.parents.retain(|runs| next.record(runs.node).is_some());
        } else {
            self.parents.clear();
        }
    }

    /// The refit's version is applied as `id`.
    pub(super) fn applied(&mut self, id: SceneVersionId) {
        self.of = Some(id);
    }

    /// Lets go of `node`'s runs: its content is another, or which children changed is not told.
    pub(super) fn forget(&mut self, node: NodeKey) {
        self.parents.retain(|runs| runs.node != node);
    }

    /// Whether `node`'s runs are kept.
    pub(super) fn keeps(&self, node: NodeKey) -> bool {
        self.parents.iter().any(|runs| runs.node == node)
    }

    /// Notes that `changed` of `node`'s children draw otherwise.
    pub(super) fn mark(&mut self, next: &VersionInner, node: NodeKey, changed: &[NodeKey]) {
        let Some(runs) = self.parents.iter_mut().find(|runs| runs.node == node) else {
            return;
        };
        let content = Geometry::new(next).record(node).content();
        for &child in changed {
            runs.mark(content, child);
        }
    }

    /// `node`'s scope folded over its runs, read first where it has none; `None` for a content
    /// too short to have any. `reads` counts the effects, slots and runs read.
    pub(super) fn fold(
        &mut self,
        next: &VersionInner,
        node: NodeKey,
        reads: &mut u64,
    ) -> Option<Scope> {
        let geometry = Geometry::new(next);
        let entries = geometry.record(node).content().structural().len();
        if entries < LONG {
            return None;
        }
        if let Some(at) = self.parents.iter().position(|runs| runs.node == node) {
            self.parents[at..].rotate_left(1);
        } else if self.parents.len() < PARENTS {
            self.parents.push(SlotRuns::new(node));
        } else {
            // The one folded longest ago gives its room.
            self.parents.rotate_left(1);
        }
        let runs = self
            .parents
            .last_mut()
            .expect("BUG: the parent was put last above");
        if runs.node == node && !runs.blocks.is_empty() {
            runs.refresh(geometry, reads);
        } else {
            runs.build(node, geometry);
            *reads += entries as u64;
        }
        *reads += runs.steps;
        Some(geometry.subtree_scope_over(node, runs))
    }
}
