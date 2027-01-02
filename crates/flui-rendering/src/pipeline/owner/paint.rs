//! Paint phase implementation: the body of `FramePass<PaintPhase>::run_paint`.

use std::num::NonZeroUsize;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::work_track::WorkKind;
use flui_foundation::{RenderId, ensure_stack};
use flui_layer::{EffectLayer, OffsetLayer, SceneWriter, StaysWithin, TransformLayer};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use crate::{
    context::{FragmentOp, FragmentScope, PaintAnchor},
    pipeline::scheduler::PhaseKind,
};

use super::PipelineOwner;

mod caught;
mod child_blocks;
mod child_order;
mod composer;
mod effect_layers;
mod in_place;
mod kept_chunks;
mod layer_updates;
mod measure;
mod node;
mod own_reach;
mod reach;
mod records;
mod retire;
mod scratch;
mod settled_tracks;
mod spilled;
mod stretches;

pub(in crate::pipeline) use child_blocks::BLOCK;
use child_blocks::ChildBlocks;
pub(super) use child_order::ChildPaintOrder;
use child_order::PaintedChildren;
use composer::{FragmentComposer, PaintOutcome, PaintVisit, SlotOutcome};
pub(super) use effect_layers::conjugate;
use effect_layers::scope_layer;
use kept_chunks::PaintedSlots;
use layer_updates::ContentPatch;
use measure::Look;
use node::{NodeStep, RecordedFor, RecordedFragment};
use reach::{Cull, FragmentReach, Reach, WalkReport};
pub(super) use records::{BoundaryRecord, FrameRecord, Orphan, RecordedFollowers, StagedScene};
use records::{RefreshOutcome, SlotPlacement};
pub(super) use scratch::PaintScratch;
pub(in crate::pipeline::owner) use settled_tracks::SettledTracks;
pub(in crate::pipeline::owner) use stretches::PaintSerials;
use stretches::{Around, Place, Spot, stands_at};

/// How far past the clips a repaint boundary's reach may lie and the boundary still be
/// placed, in the content's units (ADR-0490 §6): a viewport's default cache extent
/// (`DEFAULT_CACHE_EXTENT` in `flui-objects`' viewport core, Flutter's
/// `RenderAbstractViewport.defaultCacheExtent`), so a lazy list's rows laid out ahead of a
/// scroll are in the scene, painted, before they show.
const KEPT_BOUNDARY_MARGIN: f64 = 250.0;

// ============================================================================
// Paint phase: run_paint + helpers
// ============================================================================

impl PipelineOwner {
    /// Paints the boundaries the queue owes and buffers the patch that
    /// publishes them in `writer` (ADR-0304 §3, §8).
    ///
    /// Phase 3 of the rendering pipeline, as a **fragment composition**
    /// (sans-IO paint model): each node's `paint_raw` records a
    /// node-local fragment — draw runs, child markers, clip scopes —
    /// which is immediately replayed into its boundary's
    /// [`BoundaryContent`](flui_layer::BoundaryContent). Adjacent inline draw runs of one render object
    /// merge into a chunk, a run of another seals it (ADR-0304 §2); a
    /// repaint-boundary child gets a content of its own at `Offset::ZERO`,
    /// which its parent's content slots; clip scopes become effects.
    ///
    /// Only owed boundaries paint: a boundary absent from the queue emits
    /// nothing, one that moved emits a `Place`, and one queued only for a
    /// composited-layer update is republished with just the effect layers of
    /// the node that asked rebuilt: see [`layer_updates`]. The caller
    /// applies the patch and reports the version with
    /// [`scene_applied`](PipelineOwner::scene_applied); a patch never
    /// reported, a renewed lineage, a new pixel ratio or a pass with no root
    /// to walk makes the next pass with a root repaint from it. A pass with no
    /// root stages the retirement of every node of the scene the owner still
    /// holds, so a removed root takes its frame and boundaries with it.
    ///
    /// # Errors
    ///
    /// Returns [`crate::error::RenderError::PaintBeforeLayout`] when the
    /// paint phase begins with layout work still pending — the scheduler's
    /// layout queue is non-empty. This is the one misuse the type system
    /// cannot rule out: a caller may legally drive the phases directly
    /// (`layout_pass().into_paint()`, the bench
    /// pattern) and skip
    /// [`FramePass::run_layout`](super::FramePass::run_layout), so
    /// completeness stays a runtime gate. The empty-queue variant of that
    /// chain is designed behavior and keeps returning `Ok`.
    pub(super) fn flush_paint(
        &mut self,
        writer: &mut SceneWriter<'_>,
    ) -> crate::error::RenderResult<()> {
        // Frame-completeness gate, BEFORE the empty-paint-queue early
        // return: the paint phase began with layout work still pending. A
        // direct phase chain that skipped `run_layout` with a serviced
        // queue must be refused, not silently paint stale geometry; the
        // same chain with an EMPTY layout queue is the legitimate bench
        // pattern (`benches/semantics_assembly.rs`) and passes through.
        if self.scheduler.has_layout_work() {
            return Err(crate::error::RenderError::PaintBeforeLayout);
        }

        // A pass with nothing queued still repaints from the root when the
        // scene it would patch is not the one the records describe.
        let owed = self.root_id().is_some()
            && (self.staged_scene.is_some()
                || self.retained_pixel_ratio != self.device_pixel_ratio()
                || self
                    .scene_frame
                    .as_ref()
                    .is_none_or(|frame| frame.node.lineage() != writer.current().id().lineage()));
        // A root that left the tree leaves its frame and boundaries published,
        // and no later paint reaches them: this pass retires them.
        let scene_without_root = self.is_rootless() && self.holds_a_scene(writer.current());
        // No patch is staged past this return: one staged with a root is
        // `owed`, one staged without is `scene_without_root`.
        if !self.scheduler.has_paint_work() && !owed && !scene_without_root {
            return Ok(());
        }

        let _span = tracing::debug_span!(
            target: "flui.frame",
            "paint",
            dirty_nodes = self.scheduler.paint_queue_len(),
            // How many of those are queued only to have some node's own effect
            // layers rebuilt. A frame whose two counts are equal repainted
            // nothing — which is what distinguishes a layer-only frame from a
            // paint in a trace.
            layer_updates = self
                .scheduler
                .nodes_needing_paint()
                .iter()
                .filter(|e| matches!(e.kind, crate::pipeline::PaintKind::LayerUpdate(_)))
                .count(),
        )
        .entered();

        let track = self.work_track.upgrade();
        let _pass = track
            .as_deref()
            .map(|track| track.open_pass(WorkKind::Paint, "paint pass"));
        self.scheduler.enter_phase(PhaseKind::Paint);
        self.local_dirty.begin_paint();
        // A render object's paint that panics is caught at its node and fills
        // its box (ADR-0478), so nothing in the walk fails. A panic outside
        // every node's catch (a `tracing` subscriber, a visual-update callback)
        // unwinds out of the pass. One out of the walk, or out of the report
        // of the staged patch, commits nothing and leaves the paint queue for
        // the retry to run on (ADR-0304 §10); one after the commit leaves
        // what committed in step. Either way the phase is left before the
        // panic resumes, so the next frame does not route its marks as
        // mid-paint ones.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the paint pass leaves its phase and keeps the queue on a panic"
        )]
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.paint_in_phase(writer)))
        {
            Ok(()) => Ok(()),
            Err(payload) => {
                let _ = self.local_dirty.end_paint();
                let _ = self.scheduler.exit_phase(PhaseKind::Paint);
                std::panic::resume_unwind(payload)
            }
        }
    }

    /// The paint pass proper, between entering and leaving the phase: see
    /// [`FramePass::run_paint`](super::FramePass::run_paint).
    fn paint_in_phase(&mut self, writer: &mut SceneWriter<'_>) {
        let lineage = writer.current().id().lineage();
        // The records name nodes of the version `writer` patches only while the
        // last staged patch was applied (`scene_applied`) and the owner kept
        // its lineage; otherwise they describe a scene nobody holds, and the
        // frame repaints from the root. Retained output recorded for another
        // pixel ratio is dropped too: text shaping and hairline snapping
        // depend on it.
        let ratio_changed = self.retained_pixel_ratio != self.device_pixel_ratio();
        // A patch never reported applied holds the only copies of the contents
        // it recorded: the scene dropped its buffered operations when this
        // patch opened. They go to the writer, which drops them outside this
        // owner's borrow: their annotations are user values.
        let unapplied = match self.staged_scene.take() {
            Some(staged) => {
                self.discard_staged(staged, writer);
                true
            }
            None => false,
        };
        let renewed = self
            .scene_frame
            .as_ref()
            .is_some_and(|frame| frame.node.lineage() != lineage);
        // A pass with no root to walk drops what is queued (the residue scan
        // below), so the records stop describing the tree: forgotten, they
        // make the next root's first pass repaint from scratch, with every
        // change made while the root was gone. The nodes they named are
        // retired, so the window shows nothing of the root that left.
        if self.is_rootless() {
            self.retire_scene_without_root(writer);
            self.retained_pixel_ratio = self.device_pixel_ratio();
        } else if ratio_changed || unapplied || renewed {
            self.forget_scene();
            self.retained_pixel_ratio = self.device_pixel_ratio();
        }

        // Deepest first, the order ADR-0304 §8 paints owed boundaries in.
        self.scheduler.sort_paint_deep_first(&self.render_tree);

        // A pass that failed or unwound cleared the flags of the nodes it
        // painted and committed none of their output, so until a pass commits,
        // a node found unmarked may still differ from its records and no chunk
        // keeps its recording (ADR-0304 §2).
        let keep_chunks = !self.unrecorded_paint;
        self.unrecorded_paint = true;

        // The pass's working collections, back in the owner once it commits;
        // a pass that fails or unwinds leaves the next one fresh ones.
        let mut scratch = self.paint_scratch.take().unwrap_or_default();
        scratch.dirty_ids.clear();
        scratch.patches.clear();
        for (parent_id, slot) in self.scheduler.drain_unsettled_children() {
            scratch.composer.reach.blocks.unsettle_slot(parent_id, slot);
        }
        // Whether the walk finished, so the composer's `visited` holds which
        // queued nodes it reached — the residue scan's oracle. False when
        // there is no root to paint from, which correctly makes every queued
        // entry unreached.
        let mut walked = false;
        // The contents to paint again next frame, which placed a boundary by a
        // reach it no longer has (ADR-0490 §7).
        let mut repaint_next: SmallVec<[RenderId; 2]> = SmallVec::new();
        // Whether the commit of the paint-poison table marked a node for
        // semantics, which wakes the host once the pass ran its own code.
        let mut semantics_wake = false;
        if let Some(root_id) = self.root_id()
            && let Some(root) = self.render_tree.get(root_id)
        {
            let PaintScratch {
                dirty_ids,
                patches,
                composer: work,
            } = &mut *scratch;
            dirty_ids.extend(self.scheduler.nodes_needing_paint().iter().map(|d| d.id));
            let root_is_boundary = root.is_repaint_boundary();
            // The frame node is repainted when there is none, when the root
            // paints inline and is queued, or when the root changed: anything
            // under it is decided boundary by boundary below.
            let frame_dirty = match &self.scene_frame {
                None => true,
                Some(frame) => {
                    frame.root != root_id
                        || frame.root_is_boundary != root_is_boundary
                        || (!root_is_boundary && dirty_ids.contains(&root_id))
                }
            };
            work.reach.stretches.drop_out_of_use(
                (self.scene_frame.iter().filter_map(|frame| frame.painted_in)).chain(
                    self.boundary_records
                        .values()
                        .filter_map(|record| record.painted_in),
                ),
            );
            let mut composer =
                FragmentComposer::new(writer, work, keep_chunks, self.work_track.upgrade());
            self.settle_layer_updates(composer.work, patches);
            let mut in_place = Vec::new();
            let inputs = PaintInputs {
                dirty_set: dirty_ids,
                patches,
                frame_dirty,
            };
            self.paint_in_place(&mut composer, &inputs, &mut in_place);
            patches.extend(in_place);
            let redrawn_frame = match patches.get(&root_id) {
                Some(ContentPatch::Chunks(redrawn)) if !root_is_boundary => Some(redrawn.clone()),
                _ => None,
            };
            let inputs = PaintInputs {
                dirty_set: dirty_ids,
                patches,
                frame_dirty: frame_dirty && redrawn_frame.is_none(),
            };
            if let Some(redrawn) = redrawn_frame {
                self.publish_redrawn_frame(&mut composer, root_id, redrawn);
            }
            self.paint_owed(&mut composer, root_id, root_is_boundary, &inputs);
            let PaintOutcome { staged, counts } = composer.finish(self, lineage);
            self.counters.nodes_painted += counts.nodes_painted;
            self.counters.nodes_measured += counts.nodes_measured;
            self.counters.canvases_measured += counts.canvases_measured;
            self.counters.layers_produced += counts.layers_produced;
            self.counters.layers_reused += counts.layers_reused;
            self.counters.scene_ops += staged.ops;
            tracing::debug!(ops = staged.ops, "run_paint: patch staged");
            // From here on the pass commits. Up to the residue scan nothing runs code the
            // owner does not own; the scan's events and the wake after it do.
            self.release_dropped_layers(&staged);
            let mut staged = staged;
            while let Some(id) = work.reach_moved.pop() {
                // The reaches kept over it hold the old one: a row
                // that holds it is walked again to learn where it
                // reaches now (ADR-0490 §7).
                work.reach.forget_over(&self.render_tree, id);
                self.settle_reach(&mut staged, id, root_id, &mut repaint_next);
            }
            self.staged_scene = Some(staged);

            // The requests the patch serves are satisfied once the frame
            // commits. A pass that unwinds returns before this point, leaving
            // the flags set so the retry re-derives them; a mark refuses
            // itself while its flag is set, so a flag never cleared would
            // stop the boundary being re-queued.
            for render_id in work.consumed_updates.drain(..) {
                if let Some(node) = self.render_tree.get(render_id) {
                    node.clear_needs_composited_layer_update();
                }
            }
            // Child paint orders: a node repainted this pass replaces what it
            // recorded before; one left clean keeps it. A node that left the
            // tree takes its entry with it.
            for (render_id, order) in work.child_paint_orders.drain(..) {
                let replaced = match order {
                    Some(order) => self.last_child_paint_orders.insert(render_id, order),
                    None => self.last_child_paint_orders.remove(&render_id),
                };
                if let Some(replaced) = replaced {
                    work.order_lists.give_back(replaced);
                }
            }
            // The paints the pass caught enter the poison table and their
            // reports the queue, the poisoned nodes that painted leave it, and
            // each node that entered or left is marked for semantics, since it
            // shows or hides its subtree (ADR-0478 §3, §4). One step, which
            // runs no code the owner does not own, and the walk's own state
            // commits beside it: a later panic in the code below (a `tracing`
            // subscriber, a visual-update callback) leaves the table, the
            // queue and the semantics marks in step.
            if !work.caught.is_empty() {
                semantics_wake = self.commit_paint_poison(&mut work.caught);
            }
            // The orders the hit-test walk skips unpainted children by, and whatever
            // a render object's paint left for its hit test, changed.
            self.hit_records_revision += 1;
            walked = true;
        }

        // Dirty-list residue scan: any queued node the paint did not REACH
        // (multi-root, detached subtree, or a child the picture leaves out).
        // Clear, so that the dirty list doesn't accumulate across frames, and
        // warn of what nothing explains, so that the bug is visible.
        //
        // Keyed on what the walk recorded, not on the node still being flagged
        // needs-paint. That flag is cleared by the walk itself while a pass
        // that unwinds keeps the queue for a retry, so after such a pass the
        // flag test skips exactly the entries this scan exists to catch.
        for dirty_node in self.scheduler.nodes_needing_paint() {
            let reached = walked && scratch.composer.visited.contains(&dirty_node.id);
            if !reached && let Some(render_node) = self.render_tree.get(dirty_node.id) {
                // What keeps a subtree out of the picture is no bug: a hole on
                // purpose (ADR-0478 §4), a page another covers, a group at an
                // opacity of zero, a sliver scrolled out of view.
                if self.under_paint_poison(dirty_node.id) {
                    tracing::debug!(
                        id = %dirty_node.id,
                        depth = dirty_node.depth,
                        "run_paint: a dirty node under a render object whose paint panicked \
                         is left out; flag cleared, boundary record dropped"
                    );
                } else if self.left_out_of_the_picture(dirty_node.id) {
                    tracing::debug!(
                        id = %dirty_node.id,
                        depth = dirty_node.depth,
                        "run_paint: a dirty node is kept out of the picture on purpose; \
                         flag cleared, boundary record dropped"
                    );
                } else {
                    tracing::warn!(
                        id = %dirty_node.id,
                        depth = dirty_node.depth,
                        "run_paint: dirty node not reached by root descent (multi-root, \
                         detached subtree); \
                         paint dropped, flag cleared, boundary record dropped"
                    );
                }
                render_node.clear_needs_paint();
                // Dropping the invalidation must drop the recorded output with
                // it: the next frame that reaches this boundary would otherwise
                // slot content already known to be stale. Its node stays
                // published until the parent that names it repaints.
                if let Some(staged) = self.staged_scene.as_mut() {
                    staged.stale.push(dirty_node.id);
                }
            }
        }
        // `clear()` retains capacity (preserve Vec backing across frames).
        self.scheduler.clear_paint_queue();
        scratch.recycle();
        self.paint_scratch = Some(scratch);

        // exit_phase clears is_painting AND drains mid-paint marks back
        // into dirty so paint marks made during this pass become next-frame
        // work rather than being stranded; on the error path above too.
        let layout_during_paint = self.local_dirty.end_paint();
        let _ = self.scheduler.exit_phase(PhaseKind::Paint);
        debug_assert!(
            layout_during_paint.is_none(),
            "BUG: render object {layout_during_paint:?} requested layout during paint; \
             paint must not change geometry"
        );

        self.unrecorded_paint = false;
        for id in repaint_next {
            self.mark_needs_paint(id);
        }
        if semantics_wake {
            self.scheduler.notify_visual_update();
        }
    }

    /// Commits what the pass's paints of panicking and poisoned nodes came to
    /// into the poison table and the report queue, and marks each node that
    /// entered or left the table for semantics without waking the host.
    /// Returns whether a mark was new, so that the host is woken once the pass
    /// has run the rest of its code.
    fn commit_paint_poison(&mut self, caught: &mut caught::CaughtPaints) -> bool {
        let mut changed: SmallVec<[RenderId; 4]> = SmallVec::new();
        caught.commit(self, &mut changed);
        if !self.semantics_enabled() {
            return false;
        }
        let mut wake = false;
        for id in changed {
            if let Some(node) = self.render_tree.get(id) {
                wake |= self
                    .scheduler
                    .commit_node_needing_semantics(id, usize::from(node.depth()));
            }
        }
        wake
    }

    /// Whether the paint keeps `id` out of the picture on purpose: `id` is in the tree of the root,
    /// and at it or on the way to it there is a node whose subtree is not drawn
    /// ([`paint_enters`](Self::paint_enters)), or one its parent's last paint did not draw
    /// or its latest layout did not place.
    fn left_out_of_the_picture(&self, id: RenderId) -> bool {
        let tree = &self.render_tree;
        let mut left_out = false;
        let mut at = id;
        while let Some(node) = tree.get(at) {
            left_out = left_out || !self.paint_enters(at, node);
            let Some(parent_id) = tree.parent(at) else {
                break;
            };
            let Some(parent) = tree.get(parent_id) else {
                break;
            };
            left_out = left_out
                || !node.was_placed_by(parent_id, parent.layout_generation())
                || tree
                    .child_index(parent_id, at)
                    .is_some_and(|slot| !self.last_paint_drew_slot(parent_id, slot));
            at = parent_id;
        }
        left_out && self.root_id() == Some(at)
    }

    /// Whether `id` or one of its ancestors is in the paint-poison table, so
    /// the walk left it out of the frame on purpose.
    fn under_paint_poison(&self, id: RenderId) -> bool {
        if self.paint_poison.is_empty() {
            return false;
        }
        let mut at = Some(id);
        while let Some(node) = at {
            if self.paint_poison.contains(node) {
                return true;
            }
            at = self.render_tree.parent(node);
        }
        false
    }

    /// Paints what the queue owes (ADR-0304 §8): each queued boundary with a
    /// record and no repainting ancestor, alone, deepest first; then the
    /// frame node when it is dirty, which reaches every boundary that has no
    /// record yet through its parent's paint.
    ///
    /// A boundary under an ancestor that repaints this frame is left to that
    /// ancestor, which reaches it again if it still places it: painted alone
    /// first, it would read the anchor of the layout before, and painted
    /// twice, it would cost twice.
    fn paint_owed(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        root_id: RenderId,
        root_is_boundary: bool,
        inputs: &PaintInputs<'_>,
    ) {
        // Served once every repaint above has staged the placements it may
        // move them by.
        let mut settled_later: SmallVec<[RenderId; 4]> = SmallVec::new();
        self.unsettle_over_queued(composer);
        for queued in self.scheduler.nodes_needing_paint() {
            let id = queued.id;
            if !self.boundary_records.contains_key(&id) {
                continue;
            }
            match self.way_to(id, inputs) {
                Way::Slot => {}
                Way::Settled => self.serve_alone(composer, id, inputs),
                Way::Unsettled => settled_later.push(id),
            }
        }
        if inputs.frame_dirty {
            self.paint_frame(composer, root_id, root_is_boundary, inputs);
        }
        // Shallowest first, so a deferred boundary's placement is staged
        // before one nested in it reads it.
        for &id in settled_later.iter().rev() {
            if self.stands_in_the_frame(composer, id, inputs) {
                self.serve_alone(composer, id, inputs);
            }
        }
    }

    /// Settles what the boundary `id`, served alone, changed by reaching elsewhere
    /// (ADR-0490 §7): the reach of every record above it is stale, and the first content up
    /// the chain that placed one of them under a clip is painted again next frame, to place
    /// it by its reach as it is.
    fn settle_reach(
        &self,
        staged: &mut StagedScene,
        id: RenderId,
        root_id: RenderId,
        repaint_next: &mut SmallVec<[RenderId; 2]>,
    ) {
        let placed_of = |staged: &StagedScene, id: RenderId| match staged.records.get(&id) {
            // Left out after it was served: nothing slots it.
            Some(None) => None,
            Some(Some(RefreshOutcome::Repainted(record))) => Some(record.slot_placement),
            Some(Some(RefreshOutcome::Patched { slot_placement, .. })) => Some(*slot_placement),
            None => staged.slot_placements.get(&id).copied().or_else(|| {
                self.boundary_records
                    .get(&id)
                    .map(|record| record.slot_placement)
            }),
        };
        let mut settled = false;
        let mut at = id;
        while let Some(slot_placement) = placed_of(staged, at) {
            if slot_placement.clipped && !settled {
                settled = true;
                repaint_next.push(slot_placement.parent.unwrap_or(root_id));
            }
            let Some(parent) = slot_placement.parent else {
                break;
            };
            staged.reach_stale.push(parent);
            at = parent;
        }
    }

    /// Readies the reaches the queue may change (ADR-0490 §7): a queued boundary's content may
    /// reach elsewhere once served, and with it every content that slots it, so the reaches
    /// kept over it are forgotten, and the boundaries its record chain names are unsettled:
    /// one a clip would hide by the reach it kept is painted again before it is left out.
    fn unsettle_over_queued(&self, composer: &mut FragmentComposer<'_, '_, '_>) {
        for queued in self.scheduler.nodes_needing_paint() {
            composer
                .work
                .reach
                .forget_over(&self.render_tree, queued.id);
            if let crate::pipeline::PaintKind::LayerUpdate(targets) = &queued.kind {
                for &target in targets {
                    composer.work.reach.forget_over(&self.render_tree, target);
                }
            }
            let mut parent = self
                .boundary_records
                .get(&queued.id)
                .and_then(|record| record.slot_placement.parent);
            while let Some(id) = parent
                && composer.work.unsettled.insert(id)
            {
                parent = self
                    .boundary_records
                    .get(&id)
                    .and_then(|record| record.slot_placement.parent);
            }
        }
    }

    /// Paints the frame node's content: the device-pixel-ratio layer over the
    /// root, inline or slotted.
    fn paint_frame(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        root_id: RenderId,
        root_is_boundary: bool,
        inputs: &PaintInputs<'_>,
    ) {
        let content = self.scene_frame.as_ref().map(|frame| &frame.content);
        composer.begin_boundary(None, content, self.paint_serials.next());
        let root_layer =
            if self.device_pixel_ratio() == flui_foundation::geometry::DevicePixelRatio::ONE {
                EffectLayer::from(OffsetLayer::zero())
            } else {
                EffectLayer::from(TransformLayer::at_rest(
                    flui_foundation::geometry::Matrix4::scaling(
                        self.device_pixel_ratio().get(),
                        self.device_pixel_ratio().get(),
                        1.0,
                    ),
                ))
            };
        // The device-pixel-ratio layer is the frame's own: no render object
        // pushed it, so it is filed under the root, after the root's effects
        // in ordinal space because they live in another content.
        composer.push_layer(root_id, root_layer);
        if root_is_boundary {
            // The root sits at the frame's origin whatever its own offset says,
            // as it always has: its record carries a zero override.
            self.place_boundary(
                composer,
                root_id,
                ChildSlot {
                    origin: Offset::ZERO,
                    offset_override: Some(Offset::ZERO),
                    space: Offset::ZERO,
                    anchor: None,
                },
                Cull::Open,
                inputs,
            );
        } else {
            // A root in place of another was laid out, as were its children.
            let at = Place::IN_FRAME;
            let lineage = composer.writer.current().id().lineage();
            let published = (self.scene_frame.as_ref())
                .filter(|frame| frame.root == root_id && frame.node.lineage() == lineage)
                .filter(|_| composer.after_commit())
                .and_then(|frame| frame.painted_in);
            let around = Around::content(at, published);
            self.paint_subtree(composer, root_id, PaintSite::root(None, around), inputs);
        }
        composer.pop_layer();
        composer.finish_frame(self, root_id, root_is_boundary);
    }

    /// How this frame comes to the queued boundary `id`, by where the last one placed it. A
    /// repaint reaches only the boundaries its content slots; one nested under a clean boundary is
    /// served alone, and where its slot stands or whether it still has one is settled by the
    /// repaints above it.
    fn way_to(&self, id: RenderId, inputs: &PaintInputs<'_>) -> Way {
        let mut at = id;
        let mut nested = false;
        loop {
            let Some(record) = self.boundary_records.get(&at) else {
                // The boundary that slotted `at` last is gone from the tree, which took `at` or
                // a node above it to another parent. What paints that parent slots it there, and
                // reaches `id` no further than the first clean boundary.
                return Way::Unsettled;
            };
            let parent = record.slot_placement.parent;
            if parent.map_or(inputs.frame_dirty, |parent| inputs.repaints(parent)) {
                return if nested { Way::Unsettled } else { Way::Slot };
            }
            let Some(parent) = parent else {
                return Way::Settled;
            };
            at = parent;
            nested = true;
        }
    }

    /// Whether the slots, as the repaints of this frame staged them, lead from the frame node to
    /// the boundary `id`. They do not where a boundary above it moved to a parent that left it out.
    fn stands_in_the_frame(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        id: RenderId,
        inputs: &PaintInputs<'_>,
    ) -> bool {
        let mut at = Some(id);
        while let Some(boundary) = at {
            let Some(slot_placement) = self.placed_of(composer, boundary, inputs) else {
                return false;
            };
            at = slot_placement.parent;
        }
        true
    }

    /// Where `id`'s slot puts it: the placement the repaint of its parent staged this frame,
    /// else the one its record holds. `None` where nothing slots it: a parent painted again
    /// slots in this pass each boundary it still places, so a placement of its content before
    /// stands only for those. Read past one that lost its slot, the parents staged this frame
    /// and those of the last could name each other in a ring. A boundary served on its own
    /// before its parent, painted for it, left it out keeps the place it was served at: what
    /// is below it is painted for nothing.
    fn placed_of(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        id: RenderId,
        inputs: &PaintInputs<'_>,
    ) -> Option<SlotPlacement> {
        composer.staged_placed(id).or_else(|| {
            let record = self.boundary_records.get(&id)?;
            let painted_again = record
                .slot_placement
                .parent
                .map_or(inputs.frame_dirty, |parent| {
                    inputs.repaints(parent) || composer.repainted(parent)
                });
            (!painted_again || composer.slots(record.node)).then_some(record.slot_placement)
        })
    }

    /// The paint anchor a walk from the root would hand the boundary `id` at
    /// its slot, derived from its placements' `parent` chain (ADR-0304 §8):
    /// O(depth), and never stale, since an ancestor that moved changed only
    /// its own placement, staged this frame or recorded before.
    fn inherited_anchor(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        id: RenderId,
        inputs: &PaintInputs<'_>,
    ) -> Option<AnchorFrame> {
        let mut chain: SmallVec<[SlotPlacement; 8]> = SmallVec::new();
        let mut at = Some(id);
        while let Some(current) = at {
            let slot_placement = self.placed_of(composer, current, inputs)?;
            chain.push(slot_placement);
            if slot_placement.slot_anchor.is_some() {
                break;
            }
            at = slot_placement.parent;
        }
        // Outermost first: the frame that reaches the slot of the innermost.
        let mut frame: Option<AnchorFrame> = None;
        for (depth, slot_placement) in chain.iter().enumerate().rev() {
            let at_slot = slot_placement
                .slot_anchor
                .or_else(|| frame.map(|anchor| anchor.moved(slot_placement.space)));
            if depth == 0 {
                return at_slot;
            }
            frame = at_slot.map(|anchor| anchor.rebased(slot_placement.placement));
        }
        None
    }

    /// Serves a queued boundary whose ancestors are all clean, where its
    /// record says it stands.
    fn serve_alone(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        id: RenderId,
        inputs: &PaintInputs<'_>,
    ) {
        // A boundary a repaint above left out for a clip has no slot to be
        // served into.
        if composer.served(id) || composer.was_left_out(id) {
            return;
        }
        let Some(record) = self.boundary_records.get(&id) else {
            return;
        };
        let Some(node) = self.render_tree.get(id) else {
            return;
        };
        if !node.is_repaint_boundary() {
            return;
        }
        let placement = self
            .placed_of(composer, id, inputs)
            .map_or(record.slot_placement.placement, |slot_placement| {
                slot_placement.placement
            });
        let region_anchor = self
            .inherited_anchor(composer, id, inputs)
            .map(|anchor| anchor.rebased(placement));
        let fresh = self.refresh_boundary(composer, id, Some(record), region_anchor, false, inputs);
        if let Some(fresh) = fresh {
            // The content that slots it placed it by the reach its record kept, and keeps
            // that placement until it is painted again (ADR-0490 §7).
            if let RefreshOutcome::Repainted(repainted) = &fresh
                && repainted.reach != record.reach
            {
                composer.work.reach_moved.push(id);
            }
            composer.stage_record(id, fresh);
        }
    }

    /// Records one node's paint fragment and replays it into the
    /// composer, recursing at child markers.
    ///
    /// Per-node order: `WAS_REPAINT_BOUNDARY` is written and `NEEDS_PAINT` cleared
    /// **before** the node paints, so a paint body that re-marks its own
    /// node is caught by the debug check below instead of silently
    /// erasing the evidence.
    ///
    /// Returns what the walk learned of the subtree, how far its ink reaches in the
    /// content first, which the parent keeps to leave the subtree out of a later paint
    /// that a clip hides it from (ADR-0490).
    fn paint_subtree(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        ensure_stack(|| self.paint_subtree_impl(composer, node_id, site, inputs))
    }

    /// Body of [`Self::paint_subtree`]; split out so every recursion
    /// level enters through the [`ensure_stack`] probe.
    fn paint_subtree_impl(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        let PaintSite {
            around,
            placed_as_before,
            cull,
            ..
        } = site;
        let Some(render_node) = self.render_tree.get(node_id) else {
            return WalkReport::of(Reach::Nothing, cull);
        };
        let children = render_node.children().len();
        let owed = match self.enter_node(composer, node_id, render_node, inputs) {
            NodeStep::Passed(reach) => return WalkReport::of(reach, cull),
            NodeStep::Hole => {
                let fill = self.paint_hole(composer, node_id, render_node, site.origin, children);
                return WalkReport::of(fill, cull).painted_only();
            }
            NodeStep::Records(owed) => owed,
        };
        let recorded_fragment =
            self.record_node(composer, node_id, render_node, site, RecordedFor::Paint);
        let Some(recorded_fragment) = recorded_fragment else {
            let fill = self.paint_hole(composer, node_id, render_node, site.origin, children);
            return WalkReport::of(fill, cull).painted_only();
        };
        let RecordedFragment {
            start,
            end,
            own,
            read_anchor,
            inside,
        } = recorded_fragment;
        let mut standing = Standing::from(inside);
        // Where the fragment stood outside each moved space open now.
        let mut stood: SmallVec<[Standing; 1]> = SmallVec::new();
        composer.note_painted();
        let visit = composer.begin_visit(node_id, !owed.paint && placed_as_before && !read_anchor);
        let children_placed_as_before = placed_as_before && !owed.own && !read_anchor;

        // A node's own paint effects wrap the ENTIRE node fragment (self
        // draws AND children). The pre-fragment walk wrapped children only;
        // `paint_effects()` implementors draw nothing themselves, so the
        // visible result is identical (an opacity wraps its child's whole
        // paint).
        // Taken out while they are pushed, and put back empty: the next
        // node collects into the same buffer. A node without effects moves
        // no layer.
        let mut own_effects = std::mem::take(&mut composer.work.own_effects);
        let effect_layers = own_effects.len();
        for layer in own_effects.drain(..) {
            let layer_id = composer.push_layer(node_id, layer);
            // Record where this node's own effect layers landed, so a later
            // frame can rebuild just these and replay everything else.
            composer.record_effect_layer(node_id, layer_id, site.origin, own);
        }
        composer.work.own_effects = own_effects;

        let mut painted_children =
            PaintedChildren::with_room(self.room_for_order(composer, node_id));
        // Which slots this paint painted, to tell a child painted again.
        let mut painted_slots = PaintedSlots::default();
        let mut reach = FragmentReach::new(cull, own);
        // Blocks of children the clips hide together; a parent of few has none.
        let mut blocks = composer.work.reach.blocks.take(
            node_id,
            children,
            render_node.links().child_edits(),
            render_node.layout_generation(),
        );
        // A parent of one child is itself the subtree a clip hides.
        let leaves_out = children > 1;
        for at in start..end {
            let Standing {
                origin, scrolled, ..
            } = standing;
            let Some((slots, spliced)) = composer.children_at(at) else {
                let held = composer
                    .child_under_transform(at)
                    .and_then(|child| self.box_of_child(node_id, render_node, child));
                let Some(op) = composer.take_op(at) else {
                    break;
                };
                match op {
                    FragmentOp::PushMove(by, track) => {
                        reach.open_scroll(by, track.as_deref());
                        painted_children.open_transform();
                        let by_layer = Matrix4::translation(by.dx, by.dy, 0.0);
                        let scrolled = track.as_ref().map(|track| composer.scrolls(track));
                        let layer = match track {
                            Some(track) => TransformLayer::tracked(by_layer, track),
                            None => TransformLayer::at_rest(by_layer),
                        };
                        composer.push_layer(node_id, EffectLayer::from(layer));
                        stood.push(standing);
                        standing = Standing {
                            scrolled,
                            ..standing.in_moved_space(by)
                        };
                        continue;
                    }
                    FragmentOp::Pop if reach.is_in_move() => {
                        standing = stood.pop().unwrap_or(standing);
                    }
                    _ => {}
                }
                replay_own(
                    composer,
                    op,
                    origin,
                    &visit,
                    &mut reach,
                    &mut painted_children,
                    held,
                );
                continue;
            };
            let offset_override = match spliced {
                SplicedAt::Offset(offset) => Some(offset),
                SplicedAt::LaidOut | SplicedAt::OwnSpace(_) => None,
            };
            let mut next = slots.start;
            while next < slots.end {
                let index = next;
                if let Some(blocks) = &mut blocks
                    && offset_override.is_none()
                    && let Some((block, report)) = self.step_over(
                        composer,
                        render_node,
                        blocks,
                        index..slots.end,
                        origin,
                        reach.cull(),
                    )
                {
                    painted_slots.paint_run(
                        &mut composer.work.painted_slots,
                        children,
                        &painted_children,
                        block.clone(),
                    );
                    painted_children.paint_run(block.clone());
                    reach.add_child(report);
                    next = block.end;
                    continue;
                }
                next += 1;
                #[cfg(any(test, feature = "testing"))]
                self.probes.child_looked_at();
                if let Some(blocks) = &mut blocks {
                    blocks.come_to(index, origin);
                }
                // A second paint of a child in the content is not where
                // its first one was, and neither is its subtree's.
                let repeated = painted_slots.paint(
                    &mut composer.work.painted_slots,
                    children,
                    painted_children.slots(),
                    index,
                );
                painted_children.paint(index);
                if repeated {
                    composer.file_taken_over();
                }
                let Some((child_id, child_node)) = reach.in_sight(
                    self.sight_of_child(node_id, render_node, index),
                    scrolled.is_some(),
                ) else {
                    continue;
                };
                // Authoritative child position: RenderState.offset,
                // committed by the layout walk; paint_child_at
                // overrides it explicitly. A child placed under a transform
                // paints at the origin of a layer of its own that holds both,
                // so its recording holds neither and is kept when they change.
                let transform = self.render_tree.child_transform(child_id, child_node);
                // A repaint boundary is placed as a whole without one, and at the origin there is
                // nothing to hold.
                //
                // While a track scrolls the space it needs a layer of its own all the same: that one
                // has the track that holds its place in the window.
                let (within, stays) = match spliced {
                    SplicedAt::OwnSpace(within) => {
                        reach.depends_on_scroll();
                        let track = scrolled.and_then(|at| composer.work.scrolls.get(at.get() - 1));
                        (Some(within), track.and_then(|track| track.staying(within)))
                    }
                    SplicedAt::LaidOut | SplicedAt::Offset(_) => (None, None),
                };
                let is_apart = stays.is_some()
                    || within.is_some_and(StaysWithin::has_begun)
                        && transform.is_none()
                        && !child_node.is_repaint_boundary();
                let own_space = is_apart
                    .then(|| origin + child_node.offset())
                    .filter(|&place| {
                        (stays.is_some() || place != Offset::ZERO) && place.is_finite()
                    });
                if let Some(place) = own_space {
                    reach.open_move(place);
                    let by_layer = Matrix4::translation(place.dx, place.dy, 0.0);
                    let layer = match stays {
                        Some(track) => TransformLayer::tracked(by_layer, track),
                        None => TransformLayer::at_rest(by_layer),
                    };
                    composer.push_layer(node_id, EffectLayer::from(layer));
                }
                let Standing {
                    origin,
                    space,
                    anchor,
                    scrolled,
                } = own_space.map_or(standing, |place| Standing {
                    scrolled: None,
                    ..standing.in_moved_space(place)
                });
                let offset_override = own_space.map_or(offset_override, |_| Some(Offset::ZERO));
                let slot = match transform {
                    None => {
                        ChildSlot {
                            // Exactly the origin of the space, whatever the sum was rounded to.
                            origin: own_space.map_or(origin, |_| Offset::ZERO),
                            offset_override,
                            space,
                            anchor,
                        }
                    }
                    Some(transform) => {
                        let origin = own_space.map_or(origin, |_| Offset::ZERO);
                        let place = origin + offset_override.unwrap_or_else(|| child_node.offset());
                        let matrix = Matrix4::translation(place.dx, place.dy, 0.0) * transform;
                        // Non-finite geometry is never published (ADR-0054).
                        if !matrix.m.iter().all(|entry| entry.is_finite()) {
                            if own_space.is_some() {
                                composer.pop_layer();
                                reach.close();
                            }
                            continue;
                        }
                        reach.open_transform();
                        let placed = TransformLayer::at_rest(matrix);
                        let placed = match child_node.laid_out_size() {
                            Some(size) => placed.holding(Rect::from_origin_size(Point::ZERO, size)),
                            None => placed,
                        };
                        composer.push_layer(node_id, EffectLayer::from(placed));
                        ChildSlot {
                            origin: Offset::ZERO,
                            space: space + place,
                            offset_override: Some(Offset::ZERO),
                            anchor: anchor.map(|frame| frame.moved(place)),
                        }
                    }
                };
                let cull = reach.cull();
                let painted = if child_node.is_repaint_boundary() {
                    // Left out when a clip open here hides its content whole (ADR-0490 §6).
                    self.place_boundary(composer, child_id, slot, cull, inputs)
                } else {
                    let site = PaintSite {
                        origin: slot.position_of(child_node),
                        space: slot.space,
                        anchor: slot.anchor,
                        placed_as_before: children_placed_as_before && !repeated,
                        cull,
                        scrolled,
                        // What it left before is looked up once: the paint before this one spent its flags.
                        around: Around {
                            before: around.before.filter(|_| !repeated),
                            ..around
                        },
                    };
                    // Inline children paint in the parent's layer space,
                    // origin baked in, into pictures of their own.
                    if leaves_out && cull != Cull::Open {
                        self.paint_or_leave_out(composer, child_id, child_node, site, inputs)
                    } else {
                        // Forgotten under every parent: a reach kept while the
                        // parent had several children is not the reach of a
                        // paint made while the child was its only one.
                        composer.work.reach.forget(child_id);
                        // A child painted again leaves a stretch of its own for its own children to lie
                        // in, forgotten below with it: else they would be taken for the ones of the
                        // paint before.
                        if leaves_out || repeated || within.is_some() {
                            self.paint_or_take_over(composer, child_id, child_node, site, inputs)
                        } else {
                            self.paint_subtree(composer, child_id, site, inputs)
                        }
                    }
                };
                // A boundary is asked each time. The reach of a child under a transform is in the space
                // of its layer, and a block is judged by reaches in the parent's.
                if let Some(blocks) = &mut blocks
                    && offset_override.is_none()
                    && transform.is_none()
                    && own_space.is_none()
                    && !child_node.is_repaint_boundary()
                    && composer.work.reach.holds(child_id, false)
                {
                    blocks.learn(index, painted);
                }
                // The content holds two of it: neither is the one a later paint would look for.
                if repeated {
                    composer.work.reach.stretches.forget(child_id);
                }
                reach.add_child(painted);
                if transform.is_some() {
                    composer.pop_layer();
                    reach.close();
                    // A measure stops at it.
                    reach.only_a_paint_answers();
                }
                if own_space.is_some() {
                    composer.pop_layer();
                    reach.close();
                }
            }
        }
        if let Some(blocks) = blocks {
            composer.work.reach.blocks.put_back(node_id, blocks);
        }
        painted_slots.release(&mut composer.work.painted_slots);
        composer.end_fragment(start);

        self.keep_child_order(composer, node_id, &mut painted_children, children);

        for _ in 0..effect_layers {
            composer.pop_layer();
        }

        reach.finish(read_anchor)
    }

    /// Steps over the widest hidden block of children of `parent` starting at `slots.start` inside
    /// `slots`, painted at `origin`, when the clips open around them hide them all by the reaches
    /// kept of them, and answers the stepped range and what a look at each would have learned of
    /// them together. The mark is the one each would have been taken at: nothing is recorded
    /// between them.
    fn step_over(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        parent: &crate::storage::RenderNode,
        blocks: &mut ChildBlocks,
        slots: std::ops::Range<usize>,
        origin: Offset,
        cull: Cull,
    ) -> Option<(std::ops::Range<usize>, WalkReport)> {
        let (block, report, ask) = blocks.hidden_at(slots, origin, cull)?;
        if ask {
            let start = block.start;
            let holds = |&child: &RenderId| {
                self.render_tree
                    .get(child)
                    .is_some_and(|node| composer.work.reach.holds(child, node.owes_paint_work()))
            };
            if !parent.children().get(block.clone())?.iter().all(holds) {
                return None;
            }
            blocks.mark_block_current(start);
        }
        // Seals the parent's open run.
        composer.mark();
        Some((block, report))
    }

    /// Paints the child `child_id` into the content the composer is building, or leaves it
    /// out when the clips open around it hide all of it (ADR-0490 §3), and answers what the
    /// walk that decided learned of it.
    ///
    /// Whether the child is left out does not depend on how its reach is learned: kept
    /// since it was last recorded, measured, or painted and taken out again. The mark seals
    /// the parent's open run before each of the three, so its chunks do not depend on it
    /// either.
    fn paint_or_leave_out(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        child_node: &crate::storage::RenderNode,
        mut site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        let PaintSite { origin, cull, .. } = site;
        let mark = composer.mark();
        let look = if composer.work.drawn_parts.contains_key(&child_id) {
            // Painted already: what that learned says it.
            Look::MayShow
        } else {
            self.look(composer, child_id, child_node, site, inputs)
        };
        match look {
            Look::Hidden(report) => {
                composer.work.reach.stretches.forget(child_id);
                return report;
            }
            // A chunk is kept unread by the flags of the node that drew it, and
            // these are spent: every run below is compared.
            Look::MayShowSpent => {
                site.placed_as_before = false;
                site.around.before = None;
            }
            Look::MayShow => {}
        }
        let mut painted = self.paint_or_take_over(composer, child_id, child_node, site, inputs);
        if painted.shown.is_none() {
            composer.leave_out(mark);
            composer.work.reach.stretches.forget(child_id);
        } else if painted.reach.hidden_by(cull) {
            // A boundary that draws nothing is slotted where no clip is open, as
            // below a transform, and its reach does not say so: the child stays,
            // and is painted each time to learn it again.
            painted.reach = Reach::Pinned;
        }
        composer.work.reach.keep(child_id, origin, painted)
    }

    /// Paints the child `child_id`, one of several or in a space of its own, at `site`, or takes what it left in the
    /// content published before over whole where a walk of it would record the same.
    fn paint_or_take_over(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        child_node: &crate::storage::RenderNode,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        if let Some(report) = self.adopt_part(composer, child_id, site) {
            return report;
        }
        let PaintSite { around, .. } = site;
        let spot = Spot::from(site);
        let left = composer.work.reach.stretches.left_in(around, child_id);
        if let Some((before, left, Some(stood))) = &left
            && stood.records_alike(&spot, left.report.reach, left.len.children > 0)
            && !child_node.owes_paint_work()
            && !(left.report.follows_scroll && stood.is_scrolled(&spot))
            && composer.take_over(self, child_id, left, before.at, around.now)
        {
            return left.report;
        }
        let begins = (composer.place_now(), composer.open_visit());
        let site = PaintSite {
            around: Around {
                of: Some(child_id),
                before: left.map(|(before, ..)| before),
                now: begins.0,
            },
            ..site
        };
        let report = self.paint_subtree(composer, child_id, site, inputs);
        composer.keep_stretch(child_id, spot, begins, around, report);
        report
    }

    /// Room for the list of children `node_id` paints, as long as its last one.
    fn room_for_order(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
    ) -> ChildPaintOrder {
        let last = self.last_child_paint_orders.get(&node_id);
        composer
            .work
            .order_lists
            .take(last.map_or(0, ChildPaintOrder::len))
    }

    /// Keeps the children `node_id` painted, in the order they lie over each other and at the
    /// opacity of the scopes around them: what the input-region and presented walks
    /// follow. Most parents paint every child first to last outside any scope; only the
    /// rest keep their list, a parent that leaves children out included.
    fn keep_child_order(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        painted: &mut PaintedChildren,
        children: usize,
    ) {
        if children == 0 {
            return;
        }
        // A plain order is the absence of an entry: one is queued only
        // to record a list or to drop the one an earlier pass kept, so
        // the queue the pass keeps between frames does not grow with
        // every parent.
        if let Some(order) = painted.take_order(children) {
            composer
                .work
                .child_paint_orders
                .push((node_id, Some(order)));
        } else if self.last_child_paint_orders.contains_key(&node_id) {
            composer.work.child_paint_orders.push((node_id, None));
        }
    }

    /// Draws the box of `node_id`, whose paint panicked this pass or is
    /// poisoned, filled with [`error_fill`](crate::error::error_fill) at
    /// `origin` and without its own effects, and paints none of its
    /// `children` (ADR-0478 §1). Its child order is the empty one, so hit
    /// testing, input regions and the presented walk leave its subtree out
    /// with the frame (§4). Returns how far the fill reaches.
    fn paint_hole(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        render_node: &crate::storage::RenderNode,
        origin: Offset,
        children: usize,
    ) -> Reach {
        let recorder = &mut composer.work.recorder.0;
        recorder.begin(origin, self.device_pixel_ratio(), None, false);
        if let Some(rect) = painted_box(render_node) {
            recorder.fill_rect(rect, crate::error::error_fill());
        }
        let start = recorder.end();
        // The fill is compared with the run the node's last paint left, never
        // kept by flags alone: a chunk of the fill is not one of the node's
        // own paint, nor the other way round.
        let visit = composer.begin_visit(node_id, false);
        let fill: SmallVec<[FragmentOp; 1]> =
            composer.work.recorder.0.ops_mut().drain(start..).collect();
        let mut reach = Reach::Nothing;
        for op in fill {
            if let FragmentOp::Run(mut list) = op {
                reach.add(Reach::of_run(list.extent_at_any_scale()));
                composer.append_run(&visit, &mut list);
            }
        }
        if children > 0 {
            composer
                .work
                .child_paint_orders
                .push((node_id, Some(ChildPaintOrder::new())));
        }
        reach
    }

    /// Places the repaint boundary `child_id` in the content the composer is
    /// building: serves it (paints it afresh, patches its composited layers,
    /// or leaves it as it is), slots its node there, and places the node
    /// where the walk put it. Returns how far its content reaches there.
    ///
    /// `slot` is where the walk stands: the parent's origin in the current layer space, the
    /// paint-anchor frame in force there and what else the child is painted under. A boundary
    /// whose content the clips open there (`cull`) hide whole is served and
    /// left out: it is not slotted, and the pass takes back what serving it
    /// did (ADR-0490 §6).
    fn place_boundary(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        slot: ChildSlot,
        cull: Cull,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        ensure_stack(|| self.place_boundary_impl(composer, child_id, slot, cull, inputs))
    }

    fn place_boundary_impl(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        slot: ChildSlot,
        cull: Cull,
        inputs: &PaintInputs<'_>,
    ) -> WalkReport {
        let ChildSlot {
            origin,
            space,
            offset_override,
            anchor,
        } = slot;
        let Some(child_node) = self.render_tree.get(child_id) else {
            return WalkReport::of(Reach::Nothing, cull).painted_only();
        };
        let computed = slot.position_of(child_node);
        let committed = self.boundary_records.get(&child_id);
        // Non-finite geometry is never published (ADR-0054): the boundary stays
        // where its slot last put it, at its parent's origin when it has never
        // been placed, and its record holds that placement, so the next frame
        // finds nothing to move.
        let placement = if computed.is_finite() {
            computed
        } else {
            tracing::warn!(
                boundary = %child_id,
                offset = ?computed,
                "paint: a boundary placed at a non-finite offset keeps its last placement"
            );
            committed.map_or_else(
                || {
                    if origin.is_finite() {
                        origin
                    } else {
                        Offset::ZERO
                    }
                },
                |record| record.slot_placement.placement,
            )
        };
        // A place in a moved space comes back within its rounding: the scene is not told of that.
        let placement = committed
            .map(|record| record.slot_placement.placement)
            .filter(|&before| stands_at(before, placement))
            .unwrap_or(placement);
        let region_anchor = anchor.map(|frame| frame.rebased(placement));
        // A boundary reaches a viewport's default cache extent past its ink:
        // the rows a lazy list lays out ahead of a scroll keep their layers,
        // and a row that holds one is hidden only as far as that.
        let reach_at = |reach: Reach| reach.moved_by(placement).grown(KEPT_BOUNDARY_MARGIN);
        let served = composer.serve_mark();
        let node = if composer.served(child_id) {
            composer.node_of(self, child_id)
        } else {
            // A record whose reach a boundary below it moved is painted
            // again to learn it. One whose reach the clips here hide may be
            // moved by a boundary below it that is queued: it is painted
            // again before it is left out.
            // One a take-back unserved earlier in the pass is painted again: that
            // serve spent its paint flags.
            let unsettled = composer.retaken(child_id)
                || committed.is_some_and(|record| {
                    record.reach_stale
                        || composer.work.unsettled.contains(&child_id)
                            && reach_at(record.reach).hidden_by(cull)
                });
            let refresh_outcome = self.refresh_boundary(
                composer,
                child_id,
                committed,
                region_anchor,
                unsettled,
                inputs,
            );
            let node = match &refresh_outcome {
                Some(RefreshOutcome::Repainted(fresh)) => Some(fresh.node),
                Some(RefreshOutcome::Patched { .. }) | None => committed.map(|record| record.node),
            };
            if let Some(refresh_outcome) = refresh_outcome {
                composer.stage_record(child_id, refresh_outcome);
            }
            node
        };
        let reach = reach_at(composer.boundary_reach(self, child_id));
        let left_out = WalkReport {
            reach,
            shown: None,
            measurable: false,
            follows_scroll: false,
        };
        if reach.hidden_by(cull) {
            composer.take_back(self, served);
            return left_out;
        }
        let Some(node) = node else {
            // Every serve stages a record or keeps a committed one, so a
            // served boundary has a node; one without stays out of the scene.
            return left_out;
        };
        let slot_placement = SlotPlacement {
            origin,
            offset_override,
            // A capture stores the frame only when the anchor is a node of the
            // region being painted; an inherited one is derived again from the
            // parent's record.
            slot_anchor: anchor.filter(|frame| frame.local),
            space,
            parent: composer.current_boundary(),
            placement,
            clipped: cull != Cull::Open,
        };
        let slot_outcome = composer.slot(child_id, node);
        let before =
            committed.filter(|record| record.node == node && slot_outcome == SlotOutcome::Once);
        if slot_outcome != SlotOutcome::StandsElsewhere {
            if before.is_none_or(|record| record.slot_placement.placement != placement) {
                composer.place(node, placement);
            }
            if before.is_none_or(|record| record.slot_placement != slot_placement) {
                composer.stage_placed(child_id, slot_placement);
            }
        }
        WalkReport {
            shown: Some(reach),
            ..left_out
        }
    }

    /// What `id`'s content becomes this frame: a fresh record when it is
    /// repainted, the patched content when its composited layers are
    /// updated, `None` when it stays as `committed` holds it.
    ///
    /// A boundary without a record, queued for a repaint, or whose record was
    /// dropped as stale is painted afresh in a content of its own, at its own
    /// origin. One queued only for a composited-layer update is republished
    /// with that node's effects rebuilt, every other entry shared.
    fn refresh_boundary(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        id: RenderId,
        committed: Option<&BoundaryRecord>,
        region_anchor: Option<AnchorFrame>,
        repaint: bool,
        inputs: &PaintInputs<'_>,
    ) -> Option<RefreshOutcome> {
        composer.mark_served(id);
        if inputs.dirty_set.contains(&id) {
            composer.work.visited.insert(id);
        }
        let patch = inputs.patches.get(&id);
        let kept = committed.filter(|record| {
            !(repaint || record.stale || patch.is_none() && inputs.dirty_set.contains(&id))
        });
        if let Some(record) = kept {
            let (content, rebuilt) = match patch? {
                ContentPatch::Layers(patch) => {
                    let work = &mut *composer.work;
                    work.consumed_updates
                        .extend_from_slice(&work.patched[patch.consumed.clone()]);
                    if patch.layers.is_empty() {
                        return None;
                    }
                    tracing::trace!(
                        boundary = %id,
                        layers = patch.layers.len(),
                        "paint: composited-layer update, content republished"
                    );
                    let layers = &mut work.layer_patches[patch.layers.clone()];
                    let replaced = layers.iter_mut().filter_map(Option::take);
                    let content = (composer.writer.with_effects(&record.content, replaced))
                        .expect("BUG: a patch names entries of the content it patches");
                    composer.counts.layers_produced += patch.layers.len() as u64;
                    (content, patch.layers.len())
                }
                ContentPatch::Chunks(chunks) => {
                    // What changed drew as before.
                    if chunks.is_empty() {
                        return None;
                    }
                    tracing::trace!(
                        boundary = %id,
                        chunks = chunks.len(),
                        "paint: painted in place, content republished"
                    );
                    let content = composer.with_redrawn(&record.content, chunks.clone());
                    (content, chunks.len())
                }
            };
            composer.republish(record.node, &content, &record.children, rebuilt);
            return Some(RefreshOutcome::Patched {
                content,
                slot_placement: record.slot_placement,
            });
        }
        // A stale record's paint was owed and never made: the residue scan
        // cleared the boundary's flag, so its chunks cannot be told apart
        // from clean ones and none is kept. Nor are those of one a take-back
        // unserved earlier in the pass: that serve cleared the flags of the
        // nodes it painted and its content was dropped (ADR-0490 §7).
        // A patch of its chunks spent them too.
        let spent = composer.retaken(id) || matches!(patch, Some(ContentPatch::Chunks(_)));
        let previous = committed
            .filter(|record| !record.stale && !spent)
            .filter(|_| composer.after_commit());
        let content = previous.map(|record| &record.content);
        composer.begin_boundary(Some(id), content, self.paint_serials.next());
        let painted = previous.and_then(|record| record.painted_in);
        let around = Around::content(Place::default(), painted);
        let report =
            self.paint_subtree(composer, id, PaintSite::root(region_anchor, around), inputs);
        let build = composer.end_boundary();
        let node = match committed {
            Some(record) => record.node,
            None => composer.mint_node(),
        };
        let fresh = build.into_record(
            node,
            committed.map_or(SlotPlacement::UNPLACED, |record| record.slot_placement),
            report.shown.unwrap_or(Reach::Nothing),
            composer.effect_slot_pool(),
        );
        composer.publish(node, Arc::clone(&fresh.content));
        Some(RefreshOutcome::Repainted(fresh))
    }
}

/// The nearest paint anchor as the walk carries it down: where the current
/// layer space's origin sits in the anchor's coordinates, and the anchor's
/// size.
///
/// A node at `origin` in the layer space is at `base + origin` from the
/// anchor. Inline children share the layer space and the frame; a repaint
/// boundary starts a layer space at its own origin, so its subtree gets the
/// frame [`rebased`](Self::rebased) there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct AnchorFrame {
    base: Offset,
    size: Size,
    /// `true` while the anchor is a node of the repaint-boundary region being
    /// painted, `false` when the region inherited it from outside. A capture
    /// stores the frame only in the first case.
    local: bool,
}

impl AnchorFrame {
    /// What a node painted at `origin` in the current layer space reads.
    fn at(self, origin: Offset) -> PaintAnchor {
        PaintAnchor {
            offset: self.base + origin,
            size: self.size,
        }
    }

    /// The frame for a layer space whose origin is at `origin` in this one.
    /// It starts a new region, so the anchor is no longer local to it.
    fn rebased(self, origin: Offset) -> Self {
        Self {
            base: self.base + origin,
            size: self.size,
            local: false,
        }
    }

    /// The frame for a layer space of the same region whose origin is at
    /// `origin` in this one.
    fn moved(self, origin: Offset) -> Self {
        Self {
            base: self.base + origin,
            ..self
        }
    }
}

/// Where a fragment splices the children of one operation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SplicedAt {
    /// Each at its laid-out place.
    LaidOut,
    /// The one child at this offset in place of its own.
    Offset(Offset),
    /// The one child at its laid-out place, in a space of its own ([`FragmentOp::ChildInOwnSpace`]).
    OwnSpace(StaysWithin),
}

/// Where a parent splices one child into its content.
#[derive(Clone, Copy, Debug)]
struct ChildSlot {
    /// The parent's origin in the layer space the child is painted in.
    origin: Offset,
    /// The offset from it the parent named in place of the child's own.
    offset_override: Option<Offset>,
    /// Where that layer space begins in the content, see [`PaintSite::space`].
    space: Offset,
    /// The paint-anchor frame of that layer space.
    anchor: Option<AnchorFrame>,
}

impl ChildSlot {
    /// Where `child` stands in the layer space.
    fn position_of(&self, child: &crate::storage::RenderNode) -> Offset {
        self.origin + self.offset_override.unwrap_or_else(|| child.offset())
    }
}

/// Replays `op`, recorded by the node of `visit` painted at `origin`, which splices no child: what the
/// node draws itself, and the scopes it opens and closes. `held` is the box of the child a transform
/// it opens is for.
fn replay_own(
    composer: &mut FragmentComposer<'_, '_, '_>,
    mut op: FragmentOp,
    origin: Offset,
    visit: &PaintVisit,
    reach: &mut FragmentReach,
    painted_children: &mut PaintedChildren,
    held: Option<Rect>,
) {
    match &mut op {
        FragmentOp::Run(list) => {
            reach.add(Reach::of_run(list.extent_at_any_scale()));
            composer.append_run(visit, list);
        }
        FragmentOp::Measured(_) => {
            debug_assert!(false, "BUG: a drawing recorder measures no run");
        }
        // Its painter reads back what it drew, which a measure
        // cannot answer: the next walk paints it too.
        FragmentOp::Unmeasured => reach.only_a_paint_answers(),
        // Ink that does not move with the node is not bounded by where
        // the node is: the subtree is painted at every place it is put.
        FragmentOp::Unplaced => reach.add(Reach::Unbounded),
        FragmentOp::Push(_) => {
            let FragmentOp::Push(scope) = op else { return };
            reach.open_scope(&scope, origin);
            painted_children.open_scope(&scope);
            // Follower hit-testing: capture the RenderId -> LayerId
            // correlation as a near-free byproduct of pushing a
            // Layer::Follower: `push_layer` hands back the freshly
            // minted LayerId.
            let is_follower = matches!(scope, FragmentScope::Follower(_));
            let layer_id = composer.push_layer(visit.owner, scope_layer(scope, origin));
            if is_follower {
                composer.record_follower_correlation(visit.owner, layer_id, origin);
            }
        }
        FragmentOp::PushTransform(transform) => {
            reach.open_transform();
            painted_children.open_transform();
            composer.push_layer(
                visit.owner,
                EffectLayer::from(effect_layers::transform_layer(*transform, origin, held)),
            );
        }
        FragmentOp::Pop => {
            reach.close();
            painted_children.close_scope();
            composer.pop_layer();
        }
        FragmentOp::PushMove(..) => {
            debug_assert!(false, "BUG: the walk moves the place it stands at itself");
        }
        FragmentOp::Children(_) | FragmentOp::ChildAt { .. } | FragmentOp::ChildInOwnSpace(..) => {
            debug_assert!(
                false,
                "BUG: the walk reads the children of a fragment in place"
            );
        }
    }
}

/// Where a node is painted in the content being built, and what the content has around it
/// there.
#[derive(Clone, Copy, Debug)]
struct PaintSite {
    /// The node's origin in the layer space it is painted in.
    origin: Offset,
    /// Where the layer space begins in the content, as the paint anchors above read it: the
    /// places of the children painted under a transform around the node, each in a layer space
    /// of its own, and the moved spaces it is in, less the own moves around it, which stand for
    /// transform layers
    /// ([`RenderObject::own_move`](crate::traits::RenderObject::own_move)).
    space: Offset,
    /// The paint-anchor frame in force.
    anchor: Option<AnchorFrame>,
    /// Whether the node is painted where the content's previous paint painted it
    /// (ADR-0304 §2).
    placed_as_before: bool,
    /// What the clips open around the node leave visible (ADR-0490).
    cull: Cull,
    /// Which track of `ComposerScratch::scrolls` moves the space, counted from one.
    scrolled: Option<NonZeroUsize>,
    /// Where the stretch the node is painted in begins.
    around: Around,
}

impl PaintSite {
    /// The site of a content's root: at its origin, where it was, under no clip or transform of the
    /// content.
    fn root(anchor: Option<AnchorFrame>, around: Around) -> Self {
        Self {
            origin: Offset::ZERO,
            space: Offset::ZERO,
            anchor,
            placed_as_before: true,
            cull: Cull::Open,
            scrolled: None,
            around,
        }
    }

    /// The site inside `node`, painted at this one: moved by the node's own move, and measured
    /// from the node where it is a paint anchor. A move stands for a transform layer, inside
    /// which a paint anchor above names the place before the transform, so the move is taken out
    /// of the frame.
    fn inside(self, node: &crate::storage::RenderNode) -> Self {
        let mut inside = self;
        if let Some(by) = node.own_move() {
            inside.origin = self.origin + by;
            inside.space = self.space - by;
            inside.anchor = self.anchor.map(|frame| frame.moved(-by));
        }
        if node.is_paint_anchor() {
            inside.anchor = Some(AnchorFrame {
                base: -inside.origin,
                size: node.geometry_box().unwrap_or(Size::ZERO),
                local: true,
            });
        }
        inside
    }
}

/// Where the parts of a fragment stand in the content: in the space of the innermost scope open
/// that moves what is in it ([`FragmentOp::PushMove`]).
#[derive(Clone, Copy, Debug)]
struct Standing {
    /// The node's origin in the space.
    origin: Offset,
    /// See [`PaintSite::space`].
    space: Offset,
    /// The paint-anchor frame of the space.
    anchor: Option<AnchorFrame>,
    /// See [`PaintSite::scrolled`].
    scrolled: Option<NonZeroUsize>,
}

impl From<PaintSite> for Standing {
    fn from(site: PaintSite) -> Self {
        let PaintSite {
            origin,
            space,
            anchor,
            scrolled,
            ..
        } = site;
        Self {
            origin,
            space,
            anchor,
            scrolled,
        }
    }
}

impl Standing {
    /// The same place in a space that has moved by `by`.
    fn in_moved_space(self, by: Offset) -> Self {
        Self {
            origin: self.origin - by,
            space: self.space + by,
            anchor: self.anchor.map(|frame| frame.moved(by)),
            scrolled: self.scrolled,
        }
    }
}

/// How a frame comes to a boundary its paint queue holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// By its slot: the content that places it is painted.
    Slot,
    /// It is served alone, where its record says it stands: every content above it is clean.
    Settled,
    /// It is served alone too, if it is in the scene at all, once the repaints above it have
    /// placed what they slot.
    Unsettled,
}

/// The paint queue as one pass reads it.
struct PaintInputs<'a> {
    /// Every queued node: a boundary absent from it is clean.
    dirty_set: &'a FxHashSet<RenderId>,
    /// The queued boundaries that a patch of their content serves; any other is painted.
    patches: &'a FxHashMap<RenderId, ContentPatch>,
    /// Whether the frame node is repainted this pass.
    frame_dirty: bool,
}

impl PaintInputs<'_> {
    /// Whether the boundary `id` is queued for a repaint: its own, or one in place of a
    /// composited-layer update no patch serves.
    fn repaints(&self, id: RenderId) -> bool {
        self.dirty_set.contains(&id) && !self.patches.contains_key(&id)
    }
}

/// The box a node was laid out to, in its own space, which a clip is asked
/// about before the node is walked and a node whose paint panicked fills: a
/// box node's committed size, or a sliver's paint extent along its axis across its
/// cross-axis extent. A sliver's paint space runs from its origin over its
/// paint extent in either axis direction: a reversed sliver flips its content
/// inside that extent. `None` when the box is empty or not finite, which no
/// frame publishes (ADR-0054).
pub(super) fn painted_box(
    node: &crate::storage::RenderNode,
) -> Option<flui_foundation::geometry::Rect> {
    use flui_foundation::geometry::{Axis, Point, Rect};
    let rect = if let Some(entry) = node.as_sliver() {
        let geometry = entry.state().geometry()?;
        let constraints = entry.state().constraints()?;
        let cross = geometry
            .cross_axis_extent
            .unwrap_or(constraints.cross_axis_extent);
        match constraints.axis() {
            Axis::Horizontal => Rect::from_ltwh(0.0, 0.0, geometry.paint_extent, cross),
            Axis::Vertical => Rect::from_ltwh(0.0, 0.0, cross, geometry.paint_extent),
        }
    } else {
        Rect::from_origin_size(Point::ZERO, node.geometry_box()?)
    };
    (rect.is_finite() && !rect.is_empty()).then_some(rect)
}
