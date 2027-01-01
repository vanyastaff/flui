//! What a walk of a version skips because it cannot reach the damage
//! (ADR-0304 §9).

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::content::{BoundaryContent, Entry, EntryIndex};
use super::geometry::{Chain, Geometry, Link, Links, Reach, Scope, Steps};
use super::id::{NodeKey, SceneNodeId};
use super::version::{Address, EntryAddress, NodeRecord, SceneVersion};
use crate::damage::Region;

/// A space on the way from the surface to where a walk stands: a node's own,
/// or the one under an effect of it.
#[derive(Debug, Clone, Copy)]
struct Space {
    node: NodeKey,
    /// The effect it lies under, `None` for the node's own.
    under: Option<EntryIndex>,
    /// The position after the last entry in it.
    end: usize,
    chain: Chain,
    /// How many of the [`Steps`] the spaces around it take.
    around: usize,
    /// How many parents its node has.
    depth: u32,
}

impl Space {
    /// Whether the space under `parent`, an effect of its node or `None` for
    /// the node's own space, is this one or lies in it.
    fn leads_to(&self, parent: Option<EntryIndex>) -> bool {
        match (self.under, parent) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(under), Some(parent)) => under <= parent && parent.get() < self.end,
        }
    }
}

/// The spaces a [`SubtreeCull`] stands in, kept between frames: it borrows no
/// [`SceneVersion`], and a walk through a scene as deep as one before it asks
/// the heap for nothing (ADR-0463 §6).
#[derive(Debug, Default)]
pub struct SubtreeCullScratch {
    /// Outermost first.
    spaces: SmallVec<[Space; 8]>,
    /// The steps of their chains, each space's after those of the ones around
    /// it.
    steps: Steps,
    /// The boundaries between one the cull stands in and the one asked about, innermost first.
    below: Vec<NodeKey>,
    /// How many spaces were entered.
    #[cfg(test)]
    entered: usize,
}

impl SubtreeCullScratch {
    fn leave_all(&mut self) {
        self.spaces.clear();
        self.steps.truncate(0);
    }

    /// Enters the space of `node`, `depth` parents down, under `under`, which ends before `end`,
    /// through `links` from the innermost one.
    fn enter(
        &mut self,
        (node, depth): (NodeKey, u32),
        under: Option<EntryIndex>,
        end: usize,
        links: &Links<'_>,
    ) {
        #[cfg(test)]
        {
            self.entered += 1;
        }
        let around = self.steps.len();
        let chain = self
            .spaces
            .last()
            .map_or(Chain::SURFACE, |space| space.chain)
            .extend(links, &mut self.steps);
        self.spaces.push(Space {
            node,
            under,
            end,
            chain,
            around,
            depth,
        });
    }

    /// Leaves the innermost space.
    fn leave(&mut self) {
        if let Some(left) = self.spaces.pop() {
            self.steps.truncate(left.around);
        }
    }
}

/// Answers, for each entry a walk of one version meets, whether what it draws
/// can reach a rect of the surface (ADR-0304 §9).
///
/// It reads what each chunk, each effect with everything under it and each
/// child boundary's subtree draw through the chain above them, as the damage
/// of a patch does, so nothing a change there can reach is skipped: an
/// unbounded or non-finite reach meets every rect, an entry of an unattached
/// node or of another lineage meets none, and edges count as meeting.
///
/// It keeps the spaces the walk stands in folded, one inside the other, so an
/// entry asked in depth-first paint order costs its own mapping and the
/// clips, filters and extents above it, not the depth of the tree. One asked
/// out of that order enters its spaces again from the nearest boundary around
/// both.
pub struct SubtreeCull<'v> {
    version: &'v SceneVersion,
    rect: Rect<f64>,
    /// The rects of a region, whose bounding box `rect` is; empty when `rect`
    /// is all the cull asks about.
    rects: SmallVec<[Rect<f64>; Region::MAX]>,
    path: SubtreeCullScratch,
    links: Links<'v>,
    /// The reaches tested against the rect.
    tests: u64,
    /// The entry a run of [`Self::missed`] stopped at: asked about next, it
    /// is answered without a test.
    met: Option<EntryAddress>,
    /// The child boundary of the last slot that met the rect, where nothing cuts what its subtree
    /// draws and all of it lands in the rect ([`Self::holds`]).
    held: Option<NodeKey>,
}

impl std::fmt::Debug for SubtreeCull<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubtreeCull")
            .field("version", &self.version.id())
            .field("rect", &self.rect)
            .field("depth", &self.path.spaces.len())
            .finish_non_exhaustive()
    }
}

impl<'v> SubtreeCull<'v> {
    /// A cull of `version` by the one rect of `rects`, or by any of them where
    /// there are more, inside `rect`, which bounds them.
    pub(super) fn over(
        version: &'v SceneVersion,
        rect: Rect<f64>,
        rects: SmallVec<[Rect<f64>; Region::MAX]>,
        mut path: SubtreeCullScratch,
    ) -> Self {
        path.leave_all();
        Self {
            version,
            rect,
            rects,
            path,
            links: Links::new(),
            tests: 0,
            met: None,
            held: None,
        }
    }

    /// How many entries a walk that has reached `at` can step over because
    /// nothing they draw can land in the rect: the entry at `at` with what it
    /// holds, and the siblings after it up to the first that can. `0` where
    /// the entry at `at` can, and where `at` names no entry of the version. An
    /// entry of a node that is not attached is stepped over alone.
    ///
    /// An effect is stepped over with everything under it, a slot with its
    /// child's subtree. One that holds a child boundary or a follower draws
    /// what the version makes of it: the walk enters it, and asks about what
    /// it holds.
    ///
    /// Siblings are asked about in blocks where there are more than a block of
    /// them, and one by one only in a block that can land in the rect, so a
    /// walk over `n` of them tests on the order of `log n` reaches per one it
    /// enters. A child boundary's subtree is no part of a block, so siblings
    /// that are slots are tested one by one.
    pub fn missed(&mut self, at: EntryAddress) -> usize {
        if self.met.take() == Some(at) {
            return 0;
        }
        self.held = None;
        let Some(record) = self.record(at) else {
            return 0;
        };
        let content = record.content();
        let start = at.entry.get();
        let Some(entry) = content.entries().get(start) else {
            return 0;
        };
        let parent = entry.parent();
        if !self.stand(at.node.key(), parent) {
            return 1;
        }
        let siblings = content.siblings(parent);
        let mut rank = siblings.as_ref().map_or(0, |siblings| siblings.rank(start));
        let end = self.space().end;
        let mut position = start;
        'run: while position < end {
            // The widest block that starts here and cannot land in the rect.
            if let Some(siblings) = &siblings {
                for (span, draws) in siblings.blocks_at(rank) {
                    if self.misses(self.space().chain, draws) {
                        rank += span;
                        position = siblings.position(rank).unwrap_or(end);
                        continue 'run;
                    }
                }
            }
            if !self.misses_entry(content, position) {
                if position > start {
                    self.met = Some(EntryAddress {
                        node: at.node,
                        entry: EntryIndex::at(position),
                    });
                }
                break;
            }
            position = content.scope_end(position);
            rank += 1;
        }
        position - start
    }

    /// Whether all the subtree of `child` draws lands in the rect, asked after [`Self::missed`]
    /// stopped at its slot. Each chunk and each child boundary of `child` that no effect holds then
    /// lands there too, unless it draws nothing, so a walk asks about none of them.
    #[must_use]
    pub fn holds(&self, child: SceneNodeId) -> bool {
        self.held == Some(child.key())
    }

    /// Whether nothing the entry at `position` of `content`, in the innermost
    /// space, draws can land in the rect.
    fn misses_entry(&mut self, content: &BoundaryContent, position: usize) -> bool {
        let chain = self.space().chain;
        match &content.entries()[position] {
            Entry::Chunk { chunk, .. } => self.misses(chain, chunk.scope()),
            Entry::Effect { .. } => content
                .effect_position(EntryIndex::at(position))
                .and_then(|effect| content.effect_draws(effect))
                .is_some_and(|draws| self.misses(chain, draws)),
            Entry::Slot { node, .. } => {
                let child = self.geometry().record(node.key());
                let chain = chain.placed(child.placement());
                self.tests = self.tests.saturating_add(1);
                let drawn = chain.draws(child.scope());
                let reach = chain.outward(self.geometry(), &self.path.steps, drawn);
                // A step that leaves the whole reach as it is leaves each part of it, too.
                let held = reach == drawn && self.any_rect(|rect| contains(rect, reach));
                self.held = held.then_some(node.key());
                !held && !self.meets_rects(reach)
            }
        }
    }

    /// Whether `draws`, in the space `chain` leads into, cannot land in the
    /// rect.
    fn misses(&mut self, chain: Chain, draws: Scope) -> bool {
        self.tests = self.tests.saturating_add(1);
        let reach = chain.lands(self.geometry(), &self.path.steps, draws);
        !self.meets_rects(reach)
    }

    /// Whether `reach` meets a rect the cull asks about.
    fn meets_rects(&self, reach: Reach) -> bool {
        meets(reach, self.rect) && self.any_rect(|rect| meets(reach, rect))
    }

    /// Whether `asked` holds of a rect the cull asks about.
    fn any_rect(&self, asked: impl Fn(Rect<f64>) -> bool) -> bool {
        if self.rects.is_empty() {
            asked(self.rect)
        } else {
            self.rects.iter().any(|&rect| asked(rect))
        }
    }

    /// Gives back the storage passed to
    /// [`SceneVersion::subtree_cull_with`], its room kept.
    #[must_use]
    pub fn into_scratch(self) -> SubtreeCullScratch {
        let mut path = self.path;
        path.leave_all();
        path
    }

    /// How many reaches the cull has tested: one for each block, chunk, effect
    /// and slot [`Self::missed`] read, none for an entry it answers from the
    /// run before nor for an effect it cannot bound, and one for each address
    /// [`Self::rects_met_by_chunk`] asked about, however many rects. What a
    /// raster walk counts its cull's work by.
    #[must_use]
    pub fn reaches_tested(&self) -> u64 {
        self.tests
    }

    /// How many of `rects` the chunk at `at` can land in, through the effects
    /// above it in its node and the node's chain, edges included: a reach
    /// that is unbounded or not finite meets every rect, and an address that
    /// names no chunk of this version meets none. What a raster planner asks
    /// to count the passes a chunk would be drawn in under one pass per rect
    /// (ADR-0304 §9).
    pub fn rects_met_by_chunk(&mut self, at: EntryAddress, rects: &[Rect<f64>]) -> usize {
        self.tests = self.tests.saturating_add(1);
        let Some(Entry::Chunk { chunk, parent }) = self
            .record(at)
            .and_then(|record| record.content().entries().get(at.entry.get()))
        else {
            return 0;
        };
        if !self.stand(at.node.key(), *parent) {
            return 0;
        }
        let draws = chunk.scope();
        let reach = self
            .space()
            .chain
            .lands(self.geometry(), &self.path.steps, draws);
        rects.iter().filter(|&&rect| meets(reach, rect)).count()
    }

    fn geometry(&self) -> Geometry<'v> {
        Geometry::shown(self.version.inner())
    }

    fn record(&self, at: EntryAddress) -> Option<&'v NodeRecord> {
        self.version.held(at.node)
    }

    /// The innermost space.
    fn space(&self) -> &Space {
        self.path
            .spaces
            .last()
            .expect("BUG: the cull reads a reach only where it stands")
    }

    /// Makes the space of `node` under `parent`, `None` for the node's own,
    /// the innermost; `false` where `node` is not attached.
    fn stand(&mut self, node: NodeKey, parent: Option<EntryIndex>) -> bool {
        if let Some(space) = self.path.spaces.last()
            && space.node == node
            && space.under == parent
        {
            return true;
        }
        // Up from `node` to the nearest boundary the cull stands in, then down again: a walk asks
        // about nothing in a boundary that lands whole, so it may come from several levels above.
        let geometry = self.geometry();
        self.path.below.clear();
        let mut at = node;
        loop {
            let depth = geometry.record(at).depth();
            while (self.path.spaces.last()).is_some_and(|space| space.depth > depth) {
                self.path.leave();
            }
            if (self.path.spaces.last()).is_some_and(|space| space.node == at) {
                break;
            }
            let Some(parent) = geometry.parent(at) else {
                if at != self.version.inner().root {
                    return false;
                }
                self.enter_node(at);
                break;
            };
            self.path.below.push(at);
            at = parent;
        }
        while let Some(next) = self.path.below.pop() {
            let under = self.slot_space(at, next);
            self.leave_to(under);
            self.enter_child(at, next);
            at = next;
        }
        self.leave_to(parent);
        self.enter_effects(node, parent);
        true
    }

    /// Leaves the spaces of the innermost one's node that do not lead to the one under `parent`.
    fn leave_to(&mut self, parent: Option<EntryIndex>) {
        while !self.space().leads_to(parent) {
            self.path.leave();
        }
    }

    /// The effect of `node` its child boundary `child` is slotted under.
    fn slot_space(&self, node: NodeKey, child: NodeKey) -> Option<EntryIndex> {
        let content = self.geometry().record(node).content();
        let slot = content
            .slot_entry(child)
            .expect("BUG: a node's parent names it in a slot");
        content.entries()[slot.get()].parent()
    }

    /// Enters the own space of `child`, slotted in `node`, whose space, or one
    /// under an effect around the slot, is the innermost.
    fn enter_child(&mut self, node: NodeKey, child: NodeKey) {
        self.enter_effects(node, self.slot_space(node, child));
        self.enter_node(child);
    }

    /// Enters the own space of `node` from the one that places it.
    fn enter_node(&mut self, node: NodeKey) {
        let record = self.geometry().record(node);
        self.links.clear();
        self.links
            .push(Link::Translate(record.placement().offset()));
        let end = record.content().entries().len();
        (self.path).enter((node, record.depth()), None, end, &self.links);
    }

    /// Enters the spaces under the effects of `node` from the innermost space,
    /// one of `node`'s, to the one under `parent`.
    fn enter_effects(&mut self, node: NodeKey, parent: Option<EntryIndex>) {
        let geometry = self.geometry();
        let record = geometry.record(node);
        let content = record.content();
        let from = self.space().under;
        let mut effects: SmallVec<[EntryIndex; 8]> = SmallVec::new();
        let mut next = parent;
        while let Some(effect) = next
            && next != from
        {
            effects.push(effect);
            next = content.entries()[effect.get()].parent();
        }
        for entry in effects.into_iter().rev() {
            let position = content
                .effect_position(entry)
                .expect("BUG: an entry's parent is an effect");
            self.links.clear();
            geometry.effect_links(
                content.layer_at(position),
                Address { node, entry },
                &mut self.links,
                0,
            );
            let end = content.effect_scope(position).end();
            (self.path).enter((node, record.depth()), Some(entry), end, &self.links);
        }
    }
}

/// Whether `reach` meets `rect`, edges included; an unbounded or non-finite
/// reach meets every rect.
fn meets(reach: Reach, rect: Rect<f64>) -> bool {
    match reach {
        Reach::Nothing => false,
        Reach::Rect(reach) => {
            reach.left() <= rect.right()
                && rect.left() <= reach.right()
                && reach.top() <= rect.bottom()
                && rect.top() <= reach.bottom()
        }
        Reach::Unbounded | Reach::NonFinite => true,
    }
}

/// Whether `reach` lies in `rect`, edges included, and holds something.
fn contains(rect: Rect<f64>, reach: Reach) -> bool {
    matches!(reach, Reach::Rect(reach)
        if rect.left() <= reach.left()
            && reach.right() <= rect.right()
            && rect.top() <= reach.top()
            && reach.bottom() <= rect.bottom())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::{RenderId, SurfaceGeneration, geometry::Offset};
    use flui_painting::{Canvas, paint::Clip};

    use super::*;
    use crate::scene::{Chunk, Placement, SceneOp, SceneOwner, SurfaceKey};
    use crate::{ClipRectLayer, EffectLayer};

    /// A walk asks about nothing in a boundary that lands whole but what its effects cut, so it
    /// comes to a deep one from far above. Each of the boundaries between is entered once there,
    /// and the next one beside it starts from what both stand in, not from the root.
    ///
    /// Red-check: leave every space and enter from the root.
    ///
    /// ```diff
    /// src/scene/cull.rs
    /// -self.path.below.clear();
    /// +self.path.below.clear(); self.path.leave_all();
    /// ```
    #[test]
    fn leaves_under_one_deep_boundary_enter_it_once() {
        const SURFACE: SurfaceKey = SurfaceKey::new((64, 64), SurfaceGeneration::ZERO);
        const DEPTH: usize = 20;
        const LEAVES: usize = 10;

        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        // A boundary is published before the one that places it: outermost first here, sent in reverse.
        let mut ops = Vec::new();
        let mut around = writer.current().root();
        for _ in 0..DEPTH {
            let inner = writer.mint_node();
            let mut content = BoundaryContent::builder();
            content.slot(inner);
            ops.push(SceneOp::Publish {
                node: around,
                content: Arc::new(content.finish()),
            });
            ops.push(SceneOp::Place {
                node: inner,
                placement: Placement::try_new(Offset::ZERO).expect("finite"),
            });
            around = inner;
        }
        let leaves: Vec<_> = (0..LEAVES).map(|_| writer.mint_node()).collect();
        let mut list = BoundaryContent::builder();
        for &leaf in &leaves {
            list.slot(leaf);
        }
        ops.push(SceneOp::Publish {
            node: around,
            content: Arc::new(list.finish()),
        });
        let stamp = writer.next_content_version().expect("content version");
        for &leaf in &leaves {
            let clip = ClipRectLayer::new(Rect::from_xywh(0.0, 0.0, 8.0, 8.0), Clip::HardEdge);
            let id = RenderId::new(1);
            let mut content = BoundaryContent::builder();
            content.push_effect(EffectLayer::from(clip), id, 1);
            content.chunk(Arc::new(Chunk::new(id, 0, stamp, Canvas::new().finish())));
            content.pop_effect();
            ops.push(SceneOp::Place {
                node: leaf,
                placement: Placement::try_new(Offset::ZERO).expect("finite"),
            });
            ops.push(SceneOp::Publish {
                node: leaf,
                content: Arc::new(content.finish()),
            });
        }
        for op in ops.into_iter().rev() {
            writer.push(op);
        }
        let (loose, loose_child) = (writer.mint_node(), writer.mint_node());
        for (node, slot) in [(loose_child, None), (loose, Some(loose_child))] {
            let mut content = BoundaryContent::builder();
            if let Some(child) = slot {
                content.slot(child);
            }
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
        }
        owner.apply(SURFACE).expect("the chain applies");

        let version = owner.current();
        let mut cull = version.subtree_cull(Rect::from_xywh(0.0, 0.0, 64.0, 64.0));
        for &node in &leaves {
            cull.missed(EntryAddress {
                node,
                entry: EntryIndex::at(0),
            });
        }
        // The root, the boundaries down to the list, and each leaf.
        assert_eq!(cull.path.entered, 1 + DEPTH + LEAVES);

        // One that hangs under no slot of the surface leaves nothing behind for the next.
        for node in [loose_child, leaves[0]] {
            cull.missed(EntryAddress {
                node,
                entry: EntryIndex::at(0),
            });
        }
        assert_eq!(cull.space().node, leaves[0].key());
    }
}
