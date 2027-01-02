//! All-or-nothing patch validation, relinking, depth walk, and reindexing.

use std::sync::Arc;

use flui_foundation::SlotSet;

use super::super::content::BoundaryContent;
use super::super::footprint::{self, FootprintCost};
use super::super::id::{Lineage, NodeKey, SceneNodeId};
use super::super::pending::Contents;
use super::super::table::TableCost;
use super::super::version::{NodeRecord, SceneVersion, VersionInner, VersionSpares};
use super::slots::Slots;
use super::{SceneError, SceneOp};
use crate::damage::DamageRegion;

/// The working sets of one apply, kept by the owner so a patch allocates only
/// when the scene outgrows them.
#[derive(Debug, Default)]
pub(super) struct Scratch {
    /// Nodes the patch published or retired, in first-touch order.
    pub(super) touched: SlotSet<NodeKey>,
    /// Nodes the patch retired.
    pub(super) retired: SlotSet<NodeKey>,
    /// Children a slot of a changed content names in this patch.
    pub(super) claimed: SlotSet<NodeKey>,
    /// The children one parent's other content names, cleared per parent.
    pub(super) named: SlotSet<NodeKey>,
    /// Nodes whose parent the patch changed.
    pub(super) reparented: Vec<NodeKey>,
    pub(super) tops: Vec<NodeKey>,
    pub(super) pending: Vec<(NodeKey, u32)>,
    /// Nodes whose old index entries the patch takes out.
    pub(super) unindexed: SlotSet<NodeKey>,
    /// The link and texture buckets those entries sat in.
    pub(super) bucket_links: Vec<u64>,
    pub(super) bucket_textures: Vec<u64>,
    /// Nodes the patch placed, each once.
    pub(super) placed: SlotSet<NodeKey>,
    /// Nodes whose new content enters the indexes; drained by every patch.
    pub(super) added: Vec<(NodeKey, Arc<BoundaryContent>)>,
    /// The damage pass's working vectors.
    pub(super) damage: footprint::DamageScratch,
    /// Emptied version records and table nodes a patch writes into before
    /// allocating, from versions nobody reads any more (ADR-0304 §7).
    /// Boxed, once per owner: an owner held by value would otherwise carry its
    /// inline stocks.
    pub(super) spares: Box<VersionSpares>,
}

impl Scratch {
    pub(super) fn reset(&mut self) {
        self.touched.clear();
        self.retired.clear();
        self.claimed.clear();
        self.reparented.clear();
        self.tops.clear();
        self.pending.clear();
        self.placed.clear();
        // What a refused patch wrote is no cost of the next one.
        self.spares.take_cost();
    }
}

/// A validated patch, built on a copy of the version.
pub(super) struct BuiltPatch {
    pub(super) next: VersionInner,
    pub(super) cost: TableCost,
    pub(super) depth_updates: u64,
    pub(super) slot_reads: u64,
    pub(super) damage: DamageRegion,
    pub(super) footprint: FootprintCost,
    pub(super) replaced: Contents,
}

/// One patch's application to a copy of the current version; dropped
/// whole when the patch is refused.
pub(super) struct Patch<'a> {
    lineage: Lineage,
    base: &'a VersionInner,
    slots: &'a Slots,
    scratch: &'a mut Scratch,
    next: VersionInner,
    depth_updates: u64,
    /// Slots read to attach and detach the children of republished contents.
    slot_reads: u64,
}

impl<'a> Patch<'a> {
    pub(super) fn build(
        current: &'a SceneVersion,
        slots: &'a Slots,
        scratch: &'a mut Scratch,
        ops: &[SceneOp],
        surface: (u32, u32),
        planted: Option<usize>,
        share: bool,
    ) -> Result<BuiltPatch, SceneError> {
        scratch.reset();
        let base = current.inner();
        // A refused patch drops `next` with the spares it wrote into: they are
        // empty nodes, freed and nothing more.
        let next = base.clone();
        let mut patch = Patch {
            lineage: base.id.lineage(),
            base,
            slots,
            scratch,
            next,
            depth_updates: 0,
            slot_reads: 0,
        };
        for op in ops {
            patch.op(op)?;
        }
        // The walks below read the touch order while they write the other
        // scratch sets, so `touched` is lent out for `check` and restored
        // before the damage pass reads it.
        let touched = std::mem::take(&mut patch.scratch.touched);
        let checked = patch.check(touched.as_slice());
        patch.scratch.touched = touched;
        let skip = planted.and_then(|index| ops.get(index)).map(|op| match op {
            SceneOp::Publish { node, .. }
            | SceneOp::Place { node, .. }
            | SceneOp::Retire { node } => node.key(),
        });
        let footprint = checked.map(|()| {
            footprint::patch_damage(
                patch.base,
                &mut patch.next,
                &footprint::PatchFacts {
                    touched: &patch.scratch.touched,
                    placed: &patch.scratch.placed,
                    skip,
                    share,
                },
                surface,
                &mut patch.scratch.spares.nodes,
                &mut patch.scratch.damage,
            )
        });
        let footprint = footprint.map(|footprint| {
            // A republished or retired node's old content: the pending log
            // keeps it until the raster side acknowledges a version past it.
            let replaced = patch
                .scratch
                .touched
                .as_slice()
                .iter()
                .filter_map(|&key| patch.changed(key).and_then(|change| change.before))
                .collect::<Contents>();
            (footprint, replaced)
        });
        let ((damage, footprint_cost), replaced) = footprint?;
        Ok(BuiltPatch {
            next: patch.next,
            cost: patch.scratch.spares.take_cost(),
            depth_updates: patch.depth_updates,
            slot_reads: patch.slot_reads,
            damage,
            footprint: footprint_cost,
            replaced,
        })
    }

    fn check(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        self.relink(order)?;
        self.check_retired()?;
        self.check_ancestry()?;
        self.depths(order)?;
        self.reindex(order);
        Ok(())
    }

    fn public(&self, key: NodeKey) -> SceneNodeId {
        SceneNodeId::new(self.lineage, key)
    }

    /// The key of an id of this lineage that is its slot's live generation.
    fn own(&self, id: SceneNodeId) -> Result<NodeKey, SceneError> {
        // Before the generation: another lineage's keys overlap this one's.
        if id.lineage() != self.lineage {
            return Err(SceneError::ForeignNode(id));
        }
        self.slots.resolve(id)?;
        Ok(id.key())
    }

    /// A node the patch may name now: live in the base and not retired, or
    /// created by an earlier `Publish` of the patch.
    fn existing(&self, id: SceneNodeId) -> Result<NodeKey, SceneError> {
        let key = self.own(id)?;
        if self.scratch.retired.contains(key) {
            return Err(SceneError::StaleNode(id));
        }
        if self.next.record(key).is_none() {
            // Minted, but no Publish created it.
            return Err(SceneError::UnknownNode(id));
        }
        Ok(key)
    }

    fn touch(&mut self, key: NodeKey) {
        self.scratch.touched.insert(key);
    }

    fn op(&mut self, op: &SceneOp) -> Result<(), SceneError> {
        match op {
            SceneOp::Publish { node, content } => {
                let key = self.own(*node)?;
                if self.scratch.retired.contains(key) {
                    return Err(SceneError::StaleNode(*node));
                }
                self.touch(key);
                match self
                    .next
                    .nodes
                    .get_mut(key.table_key(), &mut self.scratch.spares.nodes)
                {
                    Some(existing) => existing.set_content(Arc::clone(content)),
                    None => {
                        self.next.nodes.insert(
                            key.table_key(),
                            NodeRecord::new(key, Arc::clone(content)),
                            &mut self.scratch.spares.nodes,
                        );
                    }
                }
            }
            SceneOp::Place { node, placement } => {
                let key = self.existing(*node)?;
                self.scratch.placed.insert(key);
                self.next
                    .nodes
                    .get_mut(key.table_key(), &mut self.scratch.spares.nodes)
                    .expect("BUG: an existing node is in the table")
                    .set_placement(*placement);
            }
            SceneOp::Retire { node } => {
                let key = self.existing(*node)?;
                if key == self.base.root {
                    return Err(SceneError::RetiredInUse(*node));
                }
                self.touch(key);
                self.next
                    .nodes
                    .remove(key.table_key(), &mut self.scratch.spares.nodes);
                self.scratch.retired.insert(key);
            }
        }
        Ok(())
    }

    /// The touched node's content in the base and in the patch, `None` where
    /// it was unchanged.
    fn changed(&self, key: NodeKey) -> Option<ContentChange> {
        let before = self.base.record(key).map(|node| Arc::clone(node.content()));
        let after = self.next.record(key).map(|node| Arc::clone(node.content()));
        match (&before, &after) {
            (Some(before), Some(after)) if Arc::ptr_eq(before, after) => None,
            _ => Some(ContentChange { before, after }),
        }
    }

    /// [`Self::changed`] where the slots may have: a composited-layer update
    /// shares the stream that holds them, so it attaches and detaches
    /// nothing.
    fn reslotted(&self, key: NodeKey) -> Option<ContentChange> {
        self.changed(key)
            .filter(|change| match (&change.before, &change.after) {
                (Some(before), Some(after)) => !before.shares_stream(after),
                _ => true,
            })
    }

    /// Detaches the children a changed content no longer names, attaches the
    /// ones it names for the first time, and records every node whose parent
    /// changed. A child named before and after keeps its parent untouched, so
    /// it writes the change in the slots and reads the slots of the
    /// republished contents alone.
    fn relink(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        // Release first, so a child moving between two republished parents is
        // attached once whatever order they were published in.
        for &parent in order {
            let Some(ContentChange {
                before: Some(before),
                after,
            }) = self.reslotted(parent)
            else {
                continue;
            };
            self.scratch.named.clear();
            for child in after.iter().flat_map(|after| after.slots()) {
                self.scratch.named.insert(child.key());
            }
            for child in before.slots() {
                self.slot_reads += 1;
                // The base's own content: every slot is of this lineage.
                let key = child.key();
                if self.scratch.named.contains(key) {
                    continue;
                }
                let detached = self
                    .next
                    .record(key)
                    .is_some_and(|node| node.parent() == Some(parent));
                if detached {
                    self.next
                        .nodes
                        .get_mut(key.table_key(), &mut self.scratch.spares.nodes)
                        .expect("BUG: a detached child is in the table")
                        .set_parent(None);
                    self.scratch.reparented.push(key);
                }
            }
        }
        for &parent in order {
            let Some(ContentChange {
                before,
                after: Some(after),
            }) = self.reslotted(parent)
            else {
                // Its slots stand, or it is retired.
                continue;
            };
            self.scratch.named.clear();
            for child in before.iter().flat_map(|before| before.slots()) {
                self.scratch.named.insert(child.key());
            }
            for child in after.slots() {
                self.slot_reads += 1;
                self.claim(parent, child)?;
            }
        }
        let (base, next) = (self.base, &self.next);
        self.scratch.reparented.retain(|child| {
            let now = next.record(*child).map(NodeRecord::parent);
            now.is_some() && now != base.record(*child).map(NodeRecord::parent)
        });
        self.scratch
            .reparented
            .sort_unstable_by_key(|child| child.slot());
        self.scratch.reparented.dedup();
        Ok(())
    }

    /// Attaches `child`, named by a slot of `parent`'s new content, unless
    /// the old content named it too.
    fn claim(&mut self, parent: NodeKey, child: SceneNodeId) -> Result<(), SceneError> {
        if child.lineage() != self.lineage {
            return Err(SceneError::ForeignNode(child));
        }
        let key = child.key();
        if key == self.base.root || key == parent {
            return Err(SceneError::OwnAncestor(child));
        }
        self.slots.resolve(child)?;
        if self.scratch.retired.contains(key) {
            return Err(SceneError::RetiredInUse(child));
        }
        let Some(node) = self.next.record(key) else {
            return Err(SceneError::UnknownNode(child));
        };
        if !self.scratch.claimed.insert(key) {
            return Err(SceneError::TwoParents(child));
        }
        if self.scratch.named.contains(key) && node.parent() == Some(parent) {
            return Ok(());
        }
        if node.parent().is_some() {
            return Err(SceneError::TwoParents(child));
        }
        self.next
            .nodes
            .get_mut(key.table_key(), &mut self.scratch.spares.nodes)
            .expect("BUG: a claimed child is in the table")
            .set_parent(Some(parent));
        self.scratch.reparented.push(key);
        Ok(())
    }

    /// A retired node must not be named by a parent whose slots the patch
    /// left as they were.
    fn check_retired(&self) -> Result<(), SceneError> {
        for &retired in self.scratch.retired.as_slice() {
            let parent = self.base.record(retired).and_then(NodeRecord::parent);
            let still_named = parent.is_some_and(|parent| {
                let before = self.base.record(parent).map(NodeRecord::content);
                let after = self.next.record(parent).map(NodeRecord::content);
                matches!((before, after), (Some(before), Some(after)) if before.shares_stream(after))
            });
            if still_named {
                return Err(SceneError::RetiredInUse(self.public(retired)));
            }
        }
        Ok(())
    }

    /// No reparented node may sit under itself.
    fn check_ancestry(&self) -> Result<(), SceneError> {
        let limit = self.next.nodes.len();
        for &child in &self.scratch.reparented {
            let mut above = self.next.record(child).and_then(NodeRecord::parent);
            let mut steps = 0usize;
            while let Some(ancestor) = above {
                if ancestor == child || steps > limit {
                    return Err(SceneError::OwnAncestor(self.public(child)));
                }
                steps += 1;
                above = self.next.record(ancestor).and_then(NodeRecord::parent);
            }
        }
        Ok(())
    }

    /// Recomputes the depth of every reparented or created node and of the
    /// subtrees under them.
    fn depths(&mut self, order: &[NodeKey]) -> Result<(), SceneError> {
        let mut tops = std::mem::take(&mut self.scratch.tops);
        let mut pending = std::mem::take(&mut self.scratch.pending);
        tops.extend_from_slice(&self.scratch.reparented);
        tops.extend(
            order
                .iter()
                .copied()
                .filter(|key| self.base.record(*key).is_none() && self.next.record(*key).is_some()),
        );
        let walked = self.walk_depths(&tops, &mut pending);
        self.scratch.tops = tops;
        self.scratch.pending = pending;
        walked
    }

    fn walk_depths(
        &mut self,
        tops: &[NodeKey],
        pending: &mut Vec<(NodeKey, u32)>,
    ) -> Result<(), SceneError> {
        for &top in tops {
            let mut depth = 0u32;
            let mut above = self.next.record(top).and_then(NodeRecord::parent);
            while let Some(ancestor) = above {
                depth = depth
                    .checked_add(1)
                    .ok_or_else(|| SceneError::DepthOverflow(self.public(top)))?;
                above = self.next.record(ancestor).and_then(NodeRecord::parent);
            }
            pending.push((top, depth));
            while let Some((key, depth)) = pending.pop() {
                let unchanged = self
                    .next
                    .record(key)
                    .is_none_or(|node| node.depth() == depth);
                if unchanged {
                    // The subtree below follows from this depth and is right.
                    continue;
                }
                let node = self
                    .next
                    .nodes
                    .get_mut(key.table_key(), &mut self.scratch.spares.nodes)
                    .expect("BUG: a node whose depth is recomputed is in the table");
                node.set_depth(depth);
                self.depth_updates += 1;
                let content = Arc::clone(node.content());
                let below = depth.checked_add(1);
                for child in content.slots() {
                    let child = child.key();
                    let attached = self
                        .next
                        .record(child)
                        .is_some_and(|node| node.parent() == Some(key));
                    if attached {
                        let depth =
                            below.ok_or_else(|| SceneError::DepthOverflow(self.public(child)))?;
                        pending.push((child, depth));
                    }
                }
            }
        }
        Ok(())
    }

    /// Moves every touched node's entries in the indexes from its old
    /// content to its new one, skipping a content whose entries in them
    /// are the old ones. Removals are batched: each bucket a
    /// removed entry sat in is filtered once per patch.
    fn reindex(&mut self, order: &[NodeKey]) {
        let mut links = std::mem::take(&mut self.scratch.bucket_links);
        let mut textures = std::mem::take(&mut self.scratch.bucket_textures);
        let mut added = std::mem::take(&mut self.scratch.added);
        links.clear();
        textures.clear();
        added.clear();
        self.scratch.unindexed.clear();
        for &key in order {
            let Some(ContentChange { before, after }) = self.changed(key) else {
                continue;
            };
            if let (Some(before), Some(after)) = (&before, &after)
                && before.same_indexes(after)
            {
                continue;
            }
            if let Some(before) = before {
                self.scratch.unindexed.insert(key);
                links.extend(before.links().iter().map(|(link, _, _)| link.id()));
                textures.extend(before.textures().map(|(texture, _)| texture.get()));
                self.next.holders.remove(
                    key,
                    &before,
                    after.as_deref(),
                    &mut self.scratch.spares.holders,
                );
            }
            if let Some(after) = after {
                added.push((key, after));
            }
        }
        links.sort_unstable();
        links.dedup();
        textures.sort_unstable();
        textures.dedup();
        let unindexed = &self.scratch.unindexed;
        self.next.unindex(
            &links,
            &textures,
            |node| unindexed.contains(node),
            &mut self.scratch.spares,
        );
        for (key, after) in added.drain(..) {
            self.next.index(key, &after, &mut self.scratch.spares);
        }
        self.scratch.bucket_links = links;
        self.scratch.bucket_textures = textures;
        self.scratch.added = added;
        #[cfg(debug_assertions)]
        for &key in order {
            let Some(node) = self.next.record(key) else {
                continue;
            };
            for (link, _, _) in node.content().links() {
                let geometry = super::super::geometry::Geometry::new(&self.next);
                let leaders = self.next.links.get(link.id()).map_or(0, |users| {
                    users
                        .leaders
                        .iter()
                        .filter(|leader| geometry.is_attached(leader.node))
                        .count()
                });
                debug_assert!(
                    leaders <= 1,
                    "BUG: two attached LeaderLayers share {link:?} in one scene"
                );
            }
        }
    }
}

/// A touched node's content before and after the patch; `None` where the
/// node is absent.
struct ContentChange {
    before: Option<Arc<BoundaryContent>>,
    after: Option<Arc<BoundaryContent>>,
}
