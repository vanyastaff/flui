//! What the owner keeps for each repaint boundary it published, the frame record, and the scene a
//! paint pass stages for `run_paint` to commit.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;
use flui_layer::{BoundaryContent, EntryIndex, SceneNodeId, SceneVersion, SceneWriter};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::super::PipelineOwner;
use super::{
    AnchorFrame,
    effect_layers::{EffectSlots, conjugate},
    reach::Reach,
};

/// What the owner keeps for each repaint boundary it published (ADR-0304 §8):
/// its node, the content it published there, and the values a walk from the
/// root would hand it at its slot, so a boundary painted alone paints as it
/// would under its parent.
#[derive(Debug)]
pub(in crate::pipeline::owner) struct BoundaryRecord {
    pub(super) node: SceneNodeId,
    pub(super) content: Arc<BoundaryContent>,
    pub(super) placed: Placed,
    /// Each node whose own effect layers this content holds, the entries of
    /// those layers, and the origin they were built at: what a
    /// composited-layer update rebuilds; `None` when there are none.
    pub(super) effect_slots: Option<Vec<(RenderId, EffectSlots)>>,
    /// Each follower effect in the content, with the origin its subtree paints
    /// at, for hit-testing and input regions.
    pub(super) followers: SmallVec<[(RenderId, EntryIndex, Offset); 1]>,
    /// The boundaries the content slots.
    pub(super) children: SmallVec<[(RenderId, SceneNodeId); 4]>,
    /// How far what the content holds reaches, in its own space: what a parent's clips are held
    /// against to leave the boundary out (ADR-0490 §6). What the content's own clips left out of
    /// it is not counted. A composited-layer update keeps it: one that would change what a node's
    /// own effects do with the reach is a paint instead ([`OwnReach`](super::own_reach::OwnReach)).
    pub(super) reach: Reach,
    /// Whether `reach` may no longer hold: a boundary the content slots, or one slotted
    /// below it, reaches elsewhere since this content was painted. The next paint that
    /// places the boundary paints it again first (ADR-0490 §7).
    pub(super) reach_stale: bool,
    /// Dropped by the residue scan: a paint was owed and never made, so the
    /// next frame that reaches the boundary repaints it into the same node.
    pub(super) stale: bool,
}

impl BoundaryRecord {
    /// What a removal of the boundary leaves to retire.
    pub(in crate::pipeline::owner) fn into_orphan(self) -> Orphan {
        Orphan {
            node: self.node,
            children: self.children,
        }
    }

    /// Each node whose own effect layers the content holds, with their
    /// entries and origin.
    pub(super) fn effect_slots(&self) -> &[(RenderId, EffectSlots)] {
        self.effect_slots.as_deref().unwrap_or_default()
    }
}

/// What the scene still holds of a boundary that left the tree: its node, retired by the paint that
/// republishes the parent that named it, and the boundaries the content published there slots. One of
/// those may have moved to another parent before the removal: its record names a node no content
/// slots once this one is retired, unless its new parent slotted it.
#[derive(Clone, Debug)]
pub(in crate::pipeline::owner) struct Orphan {
    pub(super) node: SceneNodeId,
    pub(super) children: SmallVec<[(RenderId, SceneNodeId); 4]>,
}

/// What a paint pass made of a boundary it served: a record that replaces
/// the committed one, or the committed record's content patched by a
/// composited-layer update at its placement, which keeps every other field
/// of that record.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a pass's staged value, moved into the committed records when the pass commits; boxing the repainted record would add an allocation for each boundary a frame repaints"
)]
pub(super) enum Refreshed {
    /// Painted afresh: the record replaces the committed one.
    Repainted(BoundaryRecord),
    /// The committed record, republished with `content` at `placed`: its
    /// node, effect slots, followers and children stay as they are.
    Patched {
        content: Arc<BoundaryContent>,
        placed: Placed,
    },
}

impl Refreshed {
    /// The content the pass published.
    fn into_content(self) -> Arc<BoundaryContent> {
        match self {
            Self::Repainted(record) => record.content,
            Self::Patched { content, .. } => content,
        }
    }

    /// Where the boundary's slot puts it.
    pub(super) fn placed_mut(&mut self) -> &mut Placed {
        match self {
            Self::Repainted(record) => &mut record.placed,
            Self::Patched { placed, .. } => placed,
        }
    }
}

/// Where a boundary's slot put it, as its parent's paint last placed it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    /// The parent's accumulated origin in its layer space at the slot.
    pub(super) origin: Offset,
    /// The offset the parent painted it at instead of its own, if any.
    pub(super) offset_override: Option<Offset>,
    /// The paint anchor in force at the slot when the anchor is a node of the
    /// parent's region; an inherited one is derived from the parent's record.
    pub(super) slot_anchor: Option<AnchorFrame>,
    /// The boundary that slots it, `None` for the frame node.
    pub(super) parent: Option<RenderId>,
    /// Its node's offset in the parent's content: `origin` plus its position.
    pub(super) placement: Offset,
    /// Whether a clip the parent's content opens around the slot may hide it: the parent
    /// placed it by its reach (ADR-0490 §7).
    pub(super) clipped: bool,
}

impl Placed {
    /// A record not placed yet; the slot that names it places it.
    pub(super) const UNPLACED: Self = Self {
        origin: Offset::ZERO,
        offset_override: None,
        slot_anchor: None,
        parent: None,
        placement: Offset::ZERO,
        clipped: false,
    };
}

/// The frame node a pipeline publishes its root under: the device-pixel-ratio
/// layer, and the root's slot or its inline paint.
#[derive(Clone, Debug)]
pub(in crate::pipeline::owner) struct FrameRecord {
    pub(super) node: SceneNodeId,
    pub(super) root: RenderId,
    pub(super) root_is_boundary: bool,
    pub(super) followers: SmallVec<[(RenderId, EntryIndex, Offset); 1]>,
    pub(super) children: SmallVec<[(RenderId, SceneNodeId); 4]>,
    /// The content published at `node`, whose chunks the frame's next paint
    /// keeps the unchanged ones of.
    pub(super) content: Arc<BoundaryContent>,
}

impl FrameRecord {
    /// The node the frame is published at, which the scene's root slots.
    pub(super) fn node(&self) -> SceneNodeId {
        self.node
    }
}

/// A paint pass's patch, staged until the patch it buffered is applied.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct StagedScene {
    /// What the pass made of each boundary it republished (`Some`), and the
    /// records it dropped (`None`).
    pub(super) records: FxHashMap<RenderId, Option<Refreshed>>,
    /// New placements of records the pass kept.
    pub(super) placed: FxHashMap<RenderId, Placed>,
    /// Records the residue scan found owing a paint.
    pub(super) stale: Vec<RenderId>,
    /// Records whose reach a boundary served alone below them made stale.
    pub(super) reach_stale: Vec<RenderId>,
    pub(super) frame: Option<FrameRecord>,
    /// Removed boundaries whose node is still named by a parent the pass did not
    /// republish.
    pub(super) orphans: Vec<Orphan>,
    /// How many entries of the owner's orphan list the pass read; a
    /// removal after the pass adds its nodes after them.
    pub(super) orphans_read: usize,
    /// Whether the patch retires every node the owner dropped the records of
    /// that the version it patches still holds, with no frame to publish: the
    /// retirement of the scene of a root that left the tree.
    pub(super) retires_abandoned: bool,
    /// Operations the pass buffered.
    pub(super) ops: u64,
}

impl PipelineOwner {
    /// Tells the scheduler that each boundary whose record `staged` drops holds no retained
    /// layer: a mark for paint inside it walks on to the boundary above, whose paint reaches it
    /// again, instead of stopping at a boundary no paint serves alone. The flag is set again
    /// when the walk next paints it.
    ///
    /// Made as the pass commits and not in its walk: where a pass unwinds, the record stands and
    /// a mark has to stop at it.
    pub(super) fn release_dropped_layers(&self, staged: &StagedScene) {
        for (&id, record) in &staged.records {
            if record.is_none()
                && let Some(node) = self.render_tree.get(id)
            {
                node.set_was_repaint_boundary(false);
            }
        }
    }

    /// Takes in what the patch this owner's last paint buffered became: the
    /// version it was applied as (ADR-0304 §8).
    ///
    /// Commits the paint's records, then places followers for hit-testing
    /// and input regions and reads the leaders for watches off `version`.
    /// A patch never applied is never reported: the next paint finds it
    /// staged still, drops every record, and repaints from the root, as it
    /// does after a refused patch renews the owner's lineage (ADR-0304 §10).
    ///
    /// Returns the version the watches held before, which the caller drops
    /// once it holds no borrow of this owner: its annotations are user
    /// values whose `Drop` is user code.
    #[must_use = "the version this one replaces drops its annotations, user code: drop it once no pipeline borrow is held"]
    pub fn scene_applied(
        &mut self,
        version: &flui_layer::SceneVersion,
    ) -> Option<flui_layer::SceneVersion> {
        let staged = self.staged_scene.take()?;
        let StagedScene {
            mut records,
            mut placed,
            mut stale,
            reach_stale,
            frame,
            mut orphans,
            orphans_read,
            retires_abandoned,
            ops: _,
        } = staged;
        // Boundaries removed since the pass read the owner's list left their
        // nodes after the entries it read: they wait for a later pass.
        if let Some(late) = self.orphans.get(orphans_read..) {
            orphans.extend_from_slice(late);
        }
        for (id, refreshed) in records.drain() {
            match refreshed {
                Some(Refreshed::Repainted(mut record)) if self.render_tree.get(id).is_none() => {
                    if let (Some(slots), Some(scratch)) =
                        (record.effect_slots.take(), self.paint_scratch.as_mut())
                    {
                        scratch.composer.effect_slot_vecs.give_back(slots);
                    }
                    orphans.push(record.into_orphan());
                }
                Some(Refreshed::Repainted(record)) => {
                    if record.followers.is_empty() {
                        self.follower_boundaries.remove(&id);
                    } else {
                        self.follower_boundaries.insert(id);
                    }
                    if let Some(mut prev) = self.boundary_records.insert(id, record)
                        && let (Some(slots), Some(scratch)) =
                            (prev.effect_slots.take(), self.paint_scratch.as_mut())
                    {
                        scratch.composer.effect_slot_vecs.give_back(slots);
                    }
                }
                Some(Refreshed::Patched { content, placed }) => {
                    if let Some(record) = self.boundary_records.get_mut(&id) {
                        record.content = content;
                        record.placed = placed;
                    }
                }
                None => {
                    self.follower_boundaries.remove(&id);
                    if let Some(mut prev) = self.boundary_records.remove(&id)
                        && let (Some(slots), Some(scratch)) =
                            (prev.effect_slots.take(), self.paint_scratch.as_mut())
                    {
                        scratch.composer.effect_slot_vecs.give_back(slots);
                    }
                }
            }
        }
        for (id, placed) in placed.drain() {
            if let Some(record) = self.boundary_records.get_mut(&id) {
                record.placed = placed;
            }
        }
        for id in stale.drain(..) {
            if let Some(record) = self.boundary_records.get_mut(&id) {
                record.stale = true;
            }
        }
        for id in reach_stale {
            if let Some(record) = self.boundary_records.get_mut(&id) {
                record.reach_stale = true;
            }
        }
        let previous_orphans = std::mem::replace(&mut self.orphans, orphans);
        if let Some(scratch) = self.paint_scratch.as_mut() {
            scratch.recycle_staged(records, placed, stale, previous_orphans);
        }
        // A patch with a frame, or one that retired the scene of a root that
        // left, retired every abandoned node it could still find.
        if frame.is_some() || retires_abandoned {
            self.abandoned_nodes.clear();
        }
        if let Some(frame) = frame {
            self.scene_frame = Some(frame);
        }

        // Follower hit-testing: each follower's composite-resolved transform,
        // read off the applied version the engine resolves against, one
        // algorithm for pixels and hit-tests.
        self.last_follower_transforms.clear();
        self.last_hidden_follower_ids.clear();
        self.hit_records_revision += 1;
        // The tracks a hit test reads at the time it asks about (ADR-0439 §4).
        self.tracks_settle_at = version.tracks_settle_at();
        let frame_followers = self.scene_frame.iter().flat_map(|frame| {
            frame
                .followers
                .iter()
                .map(|follower| (frame.node, follower))
        });
        let boundary_followers = self.follower_boundaries.iter().filter_map(|id| {
            let record = self.boundary_records.get(id)?;
            Some(
                record
                    .followers
                    .iter()
                    .map(|follower| (record.node, follower)),
            )
        });
        for (node, &(render_id, entry, origin)) in
            frame_followers.chain(boundary_followers.flatten())
        {
            match version.follower_transform(flui_layer::EntryAddress { node, entry }) {
                // The subtree is recorded with its accumulated origin baked
                // in and the engine applies `transform` outside it, while the
                // hit-test walk and input regions have already subtracted that
                // origin: conjugating by it gives them the mapping paint
                // applies.
                Some(transform) => {
                    self.last_follower_transforms
                        .insert(render_id, conjugate(transform, -origin));
                }
                None => {
                    self.last_hidden_follower_ids.insert(render_id);
                }
            }
        }
        // Queued, not run: listeners run in the post-frame lane. A scene is
        // applied only after the root's layout, so the root has a size. The
        // empty window that stands in otherwise leaves every leader the clip
        // `Rect::ZERO`: nothing of it is read as shown until a frame with a
        // laid-out root. A resize lays the root out again, and the paint that
        // relayout commits (`layout_batch` marks each relaid root) stages the
        // patch that brings the watches here with the new window.
        let window = self
            .root_id()
            .and_then(|root| self.render_tree.get(root)?.laid_out_size())
            .unwrap_or(flui_foundation::geometry::Size::ZERO);
        self.leader_watches
            .check(version, self.device_pixel_ratio(), window)
    }

    /// Gives up a patch that was never applied: its contents go to `writer`,
    /// its collections back to the scratch.
    pub(super) fn discard_staged(&mut self, staged: StagedScene, writer: &mut SceneWriter<'_>) {
        let StagedScene {
            mut records,
            placed,
            stale,
            orphans,
            ..
        } = staged;
        for mut refreshed in records.drain().filter_map(|(_, refreshed)| refreshed) {
            if let Refreshed::Repainted(ref mut record) = refreshed
                && let (Some(slots), Some(scratch)) =
                    (record.effect_slots.take(), self.paint_scratch.as_mut())
            {
                scratch.composer.effect_slot_vecs.give_back(slots);
            }
            writer.discard(refreshed.into_content());
        }
        if let Some(scratch) = self.paint_scratch.as_mut() {
            scratch.recycle_staged(records, placed, stale, orphans);
        }
    }

    /// The node this owner publishes its frame at, which the scene's root
    /// content slots; `None` before its first paint was applied.
    #[must_use]
    pub fn scene_frame_node(&self) -> Option<flui_layer::SceneNodeId> {
        self.staged_scene
            .as_ref()
            .and_then(|staged| staged.frame.as_ref())
            .or(self.scene_frame.as_ref())
            .map(FrameRecord::node)
    }

    /// Whether the last paint buffered a patch not reported as applied yet.
    #[must_use]
    pub fn scene_staged(&self) -> bool {
        self.staged_scene.is_some()
    }

    /// Drops every record of the scene: the next paint repaints from the
    /// root into new nodes.
    ///
    /// The nodes the records named stay owed a retirement: the scene the
    /// writer patches may still hold them, and only a `Retire` frees a node.
    pub(super) fn forget_scene(&mut self) {
        let frame = self.scene_frame.take().map(|frame| frame.node);
        let boundaries = self.boundary_records.drain().map(|(_, record)| record.node);
        self.abandoned_nodes
            .extend(frame.into_iter().chain(boundaries));
        self.abandoned_nodes
            .extend(self.orphans.drain(..).map(|orphan| orphan.node));
        self.follower_boundaries.clear();
        self.staged_scene = None;
        // A kept reach is the extent of a recording the scene held; with the
        // recordings gone (another pixel ratio records other ink) none is read.
        if let Some(scratch) = self.paint_scratch.as_mut() {
            scratch.composer.reach.clear();
        }
    }

    /// Whether no root render object in the tree is left to paint from.
    pub(super) fn is_rootless(&self) -> bool {
        self.root_id
            .is_none_or(|root| self.render_tree.get(root).is_none())
    }

    /// Whether the owner holds a scene it would leave published with no root
    /// to repaint it: a frame or boundary record, an orphan, a staged patch,
    /// or a node whose record it dropped that `current` still holds.
    pub(super) fn holds_a_scene(&self, current: &SceneVersion) -> bool {
        self.scene_frame.is_some()
            || !self.boundary_records.is_empty()
            || !self.orphans.is_empty()
            || self.staged_scene.is_some()
            || self.abandoned_in(current).next().is_some()
    }

    /// The nodes whose records the owner dropped that `current`, of the
    /// owner's lineage, still holds: what a later patch has to retire.
    fn abandoned_in<'a>(
        &'a self,
        current: &'a SceneVersion,
    ) -> impl Iterator<Item = SceneNodeId> + 'a {
        let lineage = current.id().lineage();
        self.abandoned_nodes
            .iter()
            .copied()
            .filter(move |&node| node.lineage() == lineage && current.node(node).is_some())
    }

    /// Takes down the scene of a root that left the tree: drops every record
    /// and stages a patch that retires every node of the owner's lineage
    /// still in the scene `writer` patches, the nodes dropped by an earlier
    /// pass that never staged a patch included. The caller has given up a
    /// patch staged before (`discard_staged`). With the frame record gone,
    /// [`Self::scene_frame_node`] is `None`, so the caller composes the root
    /// without the frame and the patch passes the scene's slot checks.
    pub(super) fn retire_scene_without_root(&mut self, writer: &mut SceneWriter<'_>) {
        debug_assert!(
            self.staged_scene.is_none(),
            "BUG: a staged patch is discarded before the scene is retired"
        );
        self.forget_scene();
        let mut retired: Vec<SceneNodeId> = self.abandoned_in(writer.current()).collect();
        let mut seen = rustc_hash::FxHashSet::default();
        retired.retain(|&node| seen.insert(node));
        if retired.is_empty() {
            // None of them is in the version this lineage patches: nothing
            // is left to retire.
            self.abandoned_nodes.clear();
            return;
        }
        let ops = u64::try_from(retired.len()).unwrap_or(u64::MAX);
        for node in retired {
            writer.push(flui_layer::SceneOp::Retire { node });
        }
        self.staged_scene = Some(StagedScene {
            ops,
            retires_abandoned: true,
            ..StagedScene::default()
        });
    }
}

impl PipelineOwner {
    /// Number of repaint boundaries whose published content is currently
    /// recorded.
    ///
    /// Diagnostic surface for the boundary records — a test asserting that
    /// removing a node drops its entry has nothing else to look at, and the
    /// alternative is making the map itself public.
    #[must_use]
    pub fn boundary_record_count(&self) -> usize {
        self.boundary_records.len()
    }

    /// The scene node the repaint boundary `id` is published at in the last
    /// applied version, `None` without a record.
    ///
    /// Diagnostic surface beside [`Self::boundary_record_count`]: what a test
    /// or an inspector reads a boundary's published content through.
    #[must_use]
    pub fn boundary_scene_node(&self, id: RenderId) -> Option<flui_layer::SceneNodeId> {
        self.boundary_records.get(&id).map(|record| record.node)
    }

    /// The content this owner keeps for its frame node, as the last patch reported applied left
    /// it: the root's slot, or its paint where the root is no boundary, under the layers the
    /// frame adds. `None` before the first. The `Paint` record of a frame opens with it
    /// (ADR-0406 §1).
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn frame_content(&self) -> Option<&flui_layer::BoundaryContent> {
        self.scene_frame.as_ref().map(|frame| &*frame.content)
    }

    /// The content this owner keeps for the repaint boundary `id`, as the last patch reported
    /// applied left it; `None` without a record. The owner's own copy, which the `Paint` record
    /// of a frame prints (ADR-0406 §1): the scene holds the one it was handed.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn boundary_content(&self, id: RenderId) -> Option<&flui_layer::BoundaryContent> {
        self.boundary_records
            .get(&id)
            .map(|record| &*record.content)
    }

    /// Forgets the reach kept for `id` and for every node above it.
    ///
    /// A composited-layer update changes the effects a paint of those
    /// subtrees records and marks none of them for paint. A hidden child is
    /// skipped by its kept reach, so with the reach left in place the paint
    /// that serves the update would stop above `id`, and the request would
    /// stay on the node with nothing queued for it.
    pub(in crate::pipeline::owner) fn forget_reaches_over(&mut self, id: RenderId) {
        let Some(scratch) = self.paint_scratch.as_mut() else {
            return;
        };
        let mut current = Some(id);
        while let Some(node) = current {
            scratch.composer.reach.forget(node);
            current = self.render_tree.parent(node);
        }
    }
}
