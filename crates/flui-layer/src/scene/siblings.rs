//! Runs of siblings a partial frame's walk skips in one test (ADR-0304 §9).
//!
//! The children of one parent of a content, the boundary itself or one of
//! its effects, land through one chain. A parent with more than [`BLOCK`] of
//! them is a family, and a hierarchy of blocks over its children holds what
//! each run of them draws: the block `i` of level `k` covers the children
//! from `i · BLOCK^(k+1)` on, `BLOCK^(k+1)` of them or as many as remain, and
//! the last level is one block over every child. Where the damage does not
//! reach a block, the walk steps over every child it covers.
//!
//! The levels of a family lie one after another, finest first, and where each
//! ends follows from the number of children alone, so a
//! family keeps only its blocks.

use smallvec::SmallVec;

use super::content::EntryIndex;
use super::geometry::{Reach, Scope};
use super::marks::Marks;

/// How many children a block covers at the first level, and how many blocks
/// of a level a block of the next covers.
pub(super) const BLOCK: usize = 16;

/// A parent with more than [`BLOCK`] children.
#[derive(Debug, Clone, Copy)]
struct Family {
    /// `None` for the boundary itself.
    parent: Option<EntryIndex>,
    count: u32,
    /// Where its blocks start among the [`Blocks`] that hold them.
    blocks: u32,
    first: First,
}

/// Where a [`Family`]'s first child stands.
#[derive(Debug, Clone, Copy)]
enum First {
    /// At this position, the others right after it: no child is an effect,
    /// so none holds an entry of its own, and the stream holds the blocks.
    Position(u32),
    /// At this place of [`Families::listed`], as an effect is one of the
    /// children; the content holds the blocks beside its layers.
    Listed(u32),
}

/// The families of a content, ascending by parent.
#[derive(Debug, Default)]
pub(super) struct Families {
    /// One inline: a long list is the only family of its content.
    parents: SmallVec<[Family; 1]>,
    /// The positions of the children of each family with an effect among
    /// them, family after family.
    listed: Vec<u32>,
    /// The blocks the families of each kind take, for the next one's start.
    taken: (u32, u32),
}

fn index(position: usize) -> u32 {
    u32::try_from(position).expect("BUG: a boundary's entries are indexed by u32")
}

impl Families {
    pub(super) fn clear(&mut self) {
        self.parents.clear();
        self.listed.clear();
        self.taken = (0, 0);
    }

    /// The room it holds on the heap, summed over its vectors.
    pub(super) fn room(&self) -> usize {
        let parents = if self.parents.spilled() {
            self.parents.capacity()
        } else {
            0
        };
        parents + self.listed.capacity()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.parents.is_empty()
    }

    /// How many blocks the families of one kind take ([`Self::children`]).
    pub(super) fn blocks(&self, listed: bool) -> usize {
        let blocks = if listed { self.taken.1 } else { self.taken.0 };
        // u32 to usize widens on every target FLUI builds for.
        blocks as usize
    }

    /// Adds the `count` children of `parent`, a parent after those added
    /// before it, standing one after another from `first` on.
    pub(super) fn push_run(&mut self, parent: Option<EntryIndex>, first: usize, count: usize) {
        let start = self.taken.0;
        self.taken.0 += index(blocks_over(count));
        self.push(parent, First::Position(index(first)), count, start);
    }

    /// Adds the children of `parent`, a parent after those added before it,
    /// that stand at `positions`.
    pub(super) fn push_listed(
        &mut self,
        parent: Option<EntryIndex>,
        positions: impl Iterator<Item = usize>,
    ) {
        let first = self.listed.len();
        self.listed.extend(positions.map(index));
        let count = self.listed.len() - first;
        let start = self.taken.1;
        self.taken.1 += index(blocks_over(count));
        self.push(parent, First::Listed(index(first)), count, start);
    }

    fn push(&mut self, parent: Option<EntryIndex>, first: First, count: usize, blocks: u32) {
        debug_assert!(
            count > BLOCK && self.parents.last().is_none_or(|last| last.parent < parent),
            "BUG: a family is added once, in the order of the parents, past a block of children"
        );
        self.parents.push(Family {
            parent,
            count: index(count),
            blocks,
            first,
        });
    }

    /// The positions of the children of each family of one kind, and where its
    /// blocks start, in the order they lie in: those with an effect among them
    /// where `listed`, the others where not.
    fn children(&self, listed: bool) -> impl Iterator<Item = (Children<'_>, usize)> {
        self.parents
            .iter()
            .filter(move |family| matches!(family.first, First::Listed(_)) == listed)
            // u32 to usize widens on every target FLUI builds for.
            .map(|family| (self.children_of(family), family.blocks as usize))
    }

    /// The family of `parent`, `None` where the parent has [`BLOCK`] children
    /// or fewer.
    fn family(&self, parent: Option<EntryIndex>) -> Option<&Family> {
        self.parents
            .binary_search_by_key(&parent, |family| family.parent)
            .ok()
            .map(|at| &self.parents[at])
    }

    /// The finest block over the child of `parent` at `position`, `None` where
    /// the parent has [`BLOCK`] children or fewer.
    pub(super) fn finest_block(
        &self,
        parent: Option<EntryIndex>,
        position: usize,
    ) -> Option<usize> {
        let family = self.family(parent)?;
        Some(family.blocks as usize + self.children_of(family).rank(position) / BLOCK)
    }

    /// What all the children of `parent` draw, read off `blocks`, those of the
    /// families an effect is a child in; `None` where no block is over them all,
    /// and where one of them is not known to draw less than everything, or lands where no box can say:
    /// the union of the two is the second, which hides the first.
    pub(super) fn whole(&self, parent: Option<EntryIndex>, blocks: &Blocks) -> Option<Scope> {
        let family = self.family(parent)?;
        let First::Listed(_) = family.first else {
            return None;
        };
        // u32 to usize widens on every target FLUI builds for.
        let (start, count) = (family.blocks as usize, family.count as usize);
        let last = (start + blocks_over(count)).checked_sub(1)?;
        (blocks.0.get(last).copied())
            .filter(|whole| matches!(whole.local, Reach::Nothing | Reach::Rect(_)))
    }

    fn children_of(&self, family: &Family) -> Children<'_> {
        // u32 to usize widens on every target FLUI builds for.
        let count = family.count as usize;
        match family.first {
            First::Position(first) => Children::Run {
                first: first as usize,
                count,
            },
            First::Listed(first) => {
                Children::Listed(&self.listed[first as usize..first as usize + count])
            }
        }
    }

    /// The family of `parent`, its blocks read from the `stream`'s or the
    /// `layers`', `None` where the parent has [`BLOCK`] children or fewer.
    pub(super) fn of<'c>(
        &'c self,
        parent: Option<EntryIndex>,
        stream: &'c Blocks,
        layers: &'c Blocks,
    ) -> Option<Siblings<'c>> {
        let family = self.family(parent)?;
        let blocks = match family.first {
            First::Position(_) => stream,
            First::Listed(_) => layers,
        };
        let children = self.children_of(family);
        let mut rest = &blocks.0[family.blocks as usize..];
        let mut levels = SmallVec::new();
        let mut covered = children.len();
        let mut span = 1;
        while covered > 1 {
            covered = covered.div_ceil(BLOCK);
            span *= BLOCK;
            let (level, above) = rest.split_at(covered);
            levels.push((span, level));
            rest = above;
        }
        Some(Siblings { children, levels })
    }
}

/// The positions of a family's children in its content, ascending.
#[derive(Debug, Clone, Copy)]
enum Children<'c> {
    Run { first: usize, count: usize },
    Listed(&'c [u32]),
}

impl Children<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Run { count, .. } => *count,
            Self::Listed(positions) => positions.len(),
        }
    }

    /// Which child stands at `position`, a child's.
    fn rank(&self, position: usize) -> usize {
        match self {
            Self::Run { first, .. } => position - first,
            Self::Listed(positions) => positions.partition_point(|&at| (at as usize) < position),
        }
    }

    /// Where the child of this rank stands, `None` past the last.
    fn position(&self, rank: usize) -> Option<usize> {
        match self {
            Self::Run { first, count } => (rank < *count).then(|| first + rank),
            Self::Listed(positions) => positions.get(rank).map(|&position| position as usize),
        }
    }
}

/// How many blocks a family of `children` takes, over all its levels.
fn blocks_over(children: usize) -> usize {
    let mut covered = children;
    let mut blocks = 0;
    while covered > 1 {
        covered = covered.div_ceil(BLOCK);
        blocks += covered;
    }
    blocks
}

/// The blocks of families, one after another.
#[derive(Debug, Default, Clone)]
pub(super) struct Blocks(Vec<Scope>);

impl Blocks {
    pub(super) const EMPTY: Self = Self(Vec::new());

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn room(&self) -> usize {
        self.0.capacity()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Becomes the blocks of every family of one kind of `families`
    /// ([`Families::blocks`]): `draws` answers what the child at a position
    /// draws in the space of its parent.
    pub(super) fn refill(
        &mut self,
        families: &Families,
        listed: bool,
        mut draws: impl FnMut(usize) -> Scope,
    ) {
        self.clear();
        let blocks = families.blocks(listed);
        // One allocation of the exact size the families take: growing the
        // vector would round its room up past what the content needs.
        self.0.reserve_exact(blocks);
        self.0.resize(blocks, Scope::EMPTY);
        for (children, start) in families.children(listed) {
            self.read(children, start, None, &mut draws);
        }
    }

    /// Becomes a copy of `base`.
    pub(super) fn copy_from(&mut self, base: &Self) {
        self.clear();
        self.0.reserve_exact(base.0.len());
        self.0.extend_from_slice(&base.0);
    }

    /// Reads again the blocks `stale` holds over the children of `parent`, a
    /// family an effect is a child in, and those over each that draws otherwise:
    /// it reads the siblings in the stale blocks and no others. Does nothing for
    /// a parent of too few children to have blocks, or of no effect.
    pub(super) fn refresh(
        &mut self,
        families: &Families,
        parent: Option<EntryIndex>,
        stale: &mut Marks,
        mut draws: impl FnMut(usize) -> Scope,
    ) {
        if let Some(family) = families.family(parent)
            && let First::Listed(_) = family.first
        {
            // u32 to usize widens on every target FLUI builds for.
            let start = family.blocks as usize;
            self.read(families.children_of(family), start, Some(stale), &mut draws);
        }
    }

    /// Reads the blocks over `children`, which stand from `start` on, the
    /// finest level first: every one, or those `stale` holds, to which it adds
    /// the block over each that turns out to draw otherwise.
    fn read(
        &mut self,
        children: Children<'_>,
        start: usize,
        mut stale: Option<&mut Marks>,
        draws: &mut impl FnMut(usize) -> Scope,
    ) {
        // Where the level below starts, `None` below the finest: the children.
        let mut below = None;
        let mut level = start;
        let mut covered = children.len();
        while covered > 1 {
            let blocks = covered.div_ceil(BLOCK);
            for block in 0..blocks {
                let at = level + block;
                if stale.as_ref().is_some_and(|stale| !stale.holds(at)) {
                    continue;
                }
                let run = block * BLOCK..((block + 1) * BLOCK).min(covered);
                let drawn = match below {
                    Some(below) => self.0[below + run.start..below + run.end]
                        .iter()
                        .copied()
                        .fold(Scope::EMPTY, Scope::join),
                    None => run.fold(Scope::EMPTY, |drawn, rank| {
                        let position = children
                            .position(rank)
                            .expect("BUG: a rank below the count has a child");
                        drawn.join(draws(position))
                    }),
                };
                if drawn != self.0[at] {
                    self.0[at] = drawn;
                    if blocks > 1
                        && let Some(stale) = &mut stale
                    {
                        stale.mark(level + blocks + block / BLOCK);
                    }
                }
            }
            below = Some(level);
            level += blocks;
            covered = blocks;
        }
    }
}

/// The children of one parent in paint order, with the blocks over them.
#[derive(Debug)]
pub(crate) struct Siblings<'c> {
    children: Children<'c>,
    /// Each level with how many children one of its blocks covers, finest
    /// first.
    levels: SmallVec<[(usize, &'c [Scope]); 4]>,
}

impl Siblings<'_> {
    /// Which child stands at `position`, a child's.
    pub(crate) fn rank(&self, position: usize) -> usize {
        self.children.rank(position)
    }

    /// Where the child of this rank stands, `None` past the last.
    pub(crate) fn position(&self, rank: usize) -> Option<usize> {
        self.children.position(rank)
    }

    /// The blocks that start at the child of this rank, widest first: how
    /// many children each covers and what they draw.
    pub(crate) fn blocks_at(&self, rank: usize) -> impl Iterator<Item = (usize, Scope)> + '_ {
        self.levels
            .iter()
            .rev()
            .filter(move |(span, _)| rank.is_multiple_of(*span))
            .filter_map(move |(span, blocks)| Some((*span, *blocks.get(rank / span)?)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::RenderId;
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::Canvas;
    use flui_painting::paint::{Clip, Paint};
    use flui_painting::styling::Color;

    use super::BLOCK;
    use crate::scene::content::{BoundaryContent, Chunk};
    use crate::{
        ClipRectLayer, FollowerLayer, LayerLink, OpacityLayer, SceneOwner, TransformLayer,
    };

    /// A child that lands nowhere a box can say does not hide, in the union of its siblings, one
    /// whose drawing its content cannot tell: an effect over many of them is read as one over few.
    #[test]
    fn a_child_that_is_not_finite_hides_no_follower_beside_it() {
        for siblings in [0, BLOCK * 2] {
            let mut content = BoundaryContent::builder();
            let clip = ClipRectLayer::new(Rect::from_ltrb(0.0, 0.0, 50.0, 50.0), Clip::HardEdge);
            content.push_effect(clip, RenderId::new(1), 0);
            let nowhere = TransformLayer::at_rest(Matrix4::translation(f64::NAN, 0.0, 0.0));
            content.push_effect(nowhere, RenderId::new(1), 1);
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_ltrb(0.0, 0.0, 9.0, 9.0),
                &Paint::fill(Color::RED),
            );
            let version = SceneOwner::new()
                .writer()
                .next_content_version()
                .expect("a version");
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(2),
                0,
                version,
                canvas.finish(),
            )));
            content.pop_effect();
            content.push_effect(FollowerLayer::new(LayerLink::new()), RenderId::new(1), 3);
            content.pop_effect();
            for at in 0..u32::try_from(siblings).expect("a small count") {
                content.push_effect(OpacityLayer::new(0.5), RenderId::new(1), 4 + at);
                content.pop_effect();
            }
            content.pop_effect();
            let content = content.finish();
            assert!(
                content.drawn_inside(Some(0)).is_none(),
                "beside {siblings} more"
            );
        }
    }
}
