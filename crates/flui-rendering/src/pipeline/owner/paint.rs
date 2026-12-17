//! Paint phase implementation: the body of `FramePass<PaintPhase>::run_paint`.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Size};
use flui_layer::{Effect, EntryIndex, OffsetLayer, SceneWriter, TransformLayer};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use crate::{
    context::{FragmentOp, FragmentScope, PaintAnchor},
    pipeline::scheduler::PhaseKind,
};

use super::{PaintPanicSite, PipelineOwner, subtree_arena::ensure_stack};

mod caught;
mod child_order;
mod composer;
mod effect_layers;
mod kept_chunks;
mod reach;
mod records;
mod scratch;
mod settled_tracks;

use caught::PassPaint;
pub(super) use child_order::ChildPaintOrder;
use child_order::{PaintedChild, PaintedChildren};
use composer::{FragmentComposer, PaintOutcome};
use effect_layers::{own_effect_layers, scope_layer};
use kept_chunks::PaintedSlots;
use reach::{Cull, Edge, Reach, ScopeReach};
pub(super) use records::{BoundaryRecord, FrameRecord, StagedScene};
use records::{Placed, Refreshed};
pub(super) use scratch::PaintScratch;

/// How far past the clips a repaint boundary's reach may lie and the boundary still be
/// placed, in the content's units (ADR-0442 §2): a viewport's default cache extent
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
    /// the node that asked rebuilt — see `layer_patches_for`. The caller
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
    /// (`layout_pass().into_compositing().into_paint()`, the bench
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
        let owed = self.root_id.is_some()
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
        self.scheduler.sort_paint_deep_first();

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
        scratch.layer_updates.clear();
        // Whether the walk finished, so the composer's `visited` holds which
        // queued nodes it reached — the residue scan's oracle. False when
        // there is no root to paint from, which correctly makes every queued
        // entry unreached.
        let mut walked = false;
        // The contents to paint again next frame, which placed a boundary by a
        // reach it no longer has (ADR-0442 §3).
        let mut repaint_next: SmallVec<[RenderId; 2]> = SmallVec::new();
        // Whether the commit of the paint-poison table marked a node for
        // semantics, which wakes the host once the pass ran its own code.
        let mut semantics_wake = false;
        if let Some(root_id) = self.root_id
            && let Some(root) = self.render_tree.get(root_id)
        {
            let PaintScratch {
                dirty_ids,
                layer_updates,
                composer: work,
            } = &mut *scratch;
            dirty_ids.extend(self.scheduler.nodes_needing_paint().iter().map(|d| d.id));
            // Boundaries queued only to have some node's own effect layers
            // rebuilt. The queue carries its own reason, so there is no second
            // record to reconcile and nothing here reads a node flag: after a
            // pass that failed partway the queue is what the retry runs on,
            // while every flag the walk touched is already clear.
            layer_updates.extend(self.scheduler.nodes_needing_paint().iter().filter_map(|e| {
                match &e.kind {
                    crate::pipeline::PaintKind::LayerUpdate(targets) => {
                        Some((e.id, targets.clone()))
                    }
                    crate::pipeline::PaintKind::Repaint => None,
                }
            }));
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
            let inputs = PaintInputs {
                dirty_set: dirty_ids,
                layer_updates,
                frame_dirty,
            };
            let mut composer = FragmentComposer::new(writer, work, keep_chunks);
            self.paint_owed(&mut composer, root_id, root_is_boundary, &inputs);
            let PaintOutcome { staged, counts } = composer.finish(self, lineage);
            self.counters.nodes_painted += counts.nodes_painted;
            self.counters.layers_produced += counts.layers_produced;
            self.counters.layers_reused += counts.layers_reused;
            self.counters.scene_ops += staged.ops;
            tracing::debug!(ops = staged.ops, "run_paint: patch staged");
            let mut staged = staged;
            while let Some(id) = work.reach_moved.pop() {
                // The reaches kept over it hold the old one: a row
                // that holds it is walked again to learn where it
                // reaches now (ADR-0442 §3).
                let mut at = Some(id);
                while let Some(node) = at {
                    work.reach.forget(node);
                    at = self.render_tree.parent(node);
                }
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
                match order {
                    Some(order) => {
                        self.last_child_paint_orders.insert(render_id, order);
                    }
                    None => {
                        self.last_child_paint_orders.remove(&render_id);
                    }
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
        // (multi-root, detached subtree, or a child its parent stopped laying
        // out). Warn + clear so the bug is visible AND the dirty list doesn't
        // accumulate across frames.
        //
        // Keyed on what the walk recorded, not on the node still being flagged
        // needs-paint. That flag is cleared by the walk itself while a pass
        // that unwinds keeps the queue for a retry, so after such a pass the
        // flag test skips exactly the entries this scan exists to catch.
        for dirty_node in self.scheduler.nodes_needing_paint() {
            let reached = walked && scratch.composer.visited.contains(&dirty_node.id);
            if !reached && let Some(render_node) = self.render_tree.get(dirty_node.id) {
                // The walk leaves a poisoned node's subtree out on purpose
                // (ADR-0478 §4): an entry inside the hole is no bug.
                if self.under_paint_poison(dirty_node.id) {
                    tracing::debug!(
                        id = dirty_node.id.as_u64(),
                        depth = dirty_node.depth,
                        "run_paint: a dirty node under a render object whose paint panicked \
                         is left out; flag cleared, boundary record dropped"
                    );
                } else {
                    tracing::warn!(
                        id = dirty_node.id.as_u64(),
                        depth = dirty_node.depth,
                        "run_paint: dirty node not reached by root descent (multi-root, \
                         detached subtree, or a child its parent stopped laying out); \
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
            if self.slotted_by_a_repaint(id, inputs) {
                continue;
            }
            if self.under_a_repaint(id, inputs) {
                settled_later.push(id);
                continue;
            }
            self.serve_alone(composer, id, inputs);
        }
        if inputs.frame_dirty {
            self.paint_frame(composer, root_id, root_is_boundary, inputs);
        }
        // Shallowest first, so a deferred boundary's placement is staged
        // before one nested in it reads it.
        for &id in settled_later.iter().rev() {
            self.serve_alone(composer, id, inputs);
        }
    }

    /// Settles what the boundary `id`, served alone, changed by reaching elsewhere
    /// (ADR-0442 §3): the reach of every record above it is stale, and the first content up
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
            Some(Some(Refreshed::Repainted(record))) => Some(record.placed),
            Some(Some(Refreshed::Patched { placed, .. })) => Some(*placed),
            None => staged
                .placed
                .get(&id)
                .copied()
                .or_else(|| self.boundary_records.get(&id).map(|record| record.placed)),
        };
        let mut settled = false;
        let mut at = id;
        while let Some(placed) = placed_of(staged, at) {
            if placed.clipped && !settled {
                settled = true;
                repaint_next.push(placed.parent.unwrap_or(root_id));
            }
            let Some(parent) = placed.parent else {
                break;
            };
            staged.reach_stale.push(parent);
            at = parent;
        }
    }

    /// Readies the reaches the queue may change (ADR-0442 §3): a queued boundary's content may
    /// reach elsewhere once served, and with it every content that slots it, so the reaches
    /// kept over it are forgotten, and the boundaries its record chain names are unsettled:
    /// one a clip would hide by the reach it kept is painted again before it is left out.
    fn unsettle_over_queued(&self, composer: &mut FragmentComposer<'_, '_, '_>) {
        for queued in self.scheduler.nodes_needing_paint() {
            let mut at = Some(queued.id);
            while let Some(node) = at {
                composer.work.reach.forget(node);
                at = self.render_tree.parent(node);
            }
            let mut parent = self
                .boundary_records
                .get(&queued.id)
                .and_then(|record| record.placed.parent);
            while let Some(id) = parent
                && composer.work.unsettled.insert(id)
            {
                parent = self
                    .boundary_records
                    .get(&id)
                    .and_then(|record| record.placed.parent);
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
        composer.begin_boundary(None, self.scene_frame.as_ref().map(|frame| &frame.content));
        let root_layer =
            if self.device_pixel_ratio() == flui_foundation::geometry::DevicePixelRatio::ONE {
                Effect::from(OffsetLayer::zero())
            } else {
                Effect::from(TransformLayer::at_rest(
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
                Offset::ZERO,
                Some(Offset::ZERO),
                None,
                (Cull::Open, Edge::at(self.device_pixel_ratio())),
                inputs,
            );
        } else {
            self.paint_subtree(
                composer,
                root_id,
                PaintSite::root(None, Edge::at(self.device_pixel_ratio())),
                inputs,
            );
        }
        composer.pop_layer();
        composer.finish_frame(self, root_id, root_is_boundary);
    }

    /// Whether the walk of another content reaches the boundary `id` this
    /// frame, so it is not served alone: its parent's content (the frame
    /// node's, for a top-level boundary) is repainted, which paints it at its
    /// slot. A repaint reaches only the boundaries its content slots; one
    /// nested under a clean boundary is served alone. A boundary whose chain
    /// no longer reaches the frame node is not served at all.
    fn slotted_by_a_repaint(&self, id: RenderId, inputs: &PaintInputs<'_>) -> bool {
        let Some(record) = self.boundary_records.get(&id) else {
            return true;
        };
        let reached = match record.placed.parent {
            None => inputs.frame_dirty,
            Some(parent) => inputs.repaints(parent),
        };
        if reached {
            return true;
        }
        let mut at = record.placed.parent;
        while let Some(ancestor) = at {
            let Some(record) = self.boundary_records.get(&ancestor) else {
                // A chain broken by a removed ancestor reaches nothing.
                return true;
            };
            at = record.placed.parent;
        }
        false
    }

    /// Whether a boundary above `id`'s parent repaints this frame, or the
    /// frame node does above a chain of clean boundaries: that repaint may
    /// move the clean boundaries between, so `id` is served alone only once
    /// their placements are staged.
    fn under_a_repaint(&self, id: RenderId, inputs: &PaintInputs<'_>) -> bool {
        let mut at = self
            .boundary_records
            .get(&id)
            .and_then(|record| record.placed.parent);
        while let Some(ancestor) = at {
            let Some(record) = self.boundary_records.get(&ancestor) else {
                return false;
            };
            match record.placed.parent {
                Some(parent) if inputs.repaints(parent) => return true,
                Some(parent) => at = Some(parent),
                None => return inputs.frame_dirty,
            }
        }
        false
    }

    /// Where `id`'s slot puts it: the placement staged this frame when its
    /// parent's repaint placed it, else the one its record holds.
    fn placed_of(&self, composer: &FragmentComposer<'_, '_, '_>, id: RenderId) -> Option<Placed> {
        composer
            .staged_placed(id)
            .or_else(|| self.boundary_records.get(&id).map(|record| record.placed))
    }

    /// The paint anchor a walk from the root would hand the boundary `id` at
    /// its slot, derived from its placements' `parent` chain (ADR-0304 §8):
    /// O(depth), and never stale, since an ancestor that moved changed only
    /// its own placement, staged this frame or recorded before.
    fn inherited_anchor(
        &self,
        composer: &FragmentComposer<'_, '_, '_>,
        id: RenderId,
    ) -> Option<AnchorFrame> {
        let mut chain: SmallVec<[Placed; 8]> = SmallVec::new();
        let mut at = Some(id);
        while let Some(current) = at {
            let placed = self.placed_of(composer, current)?;
            chain.push(placed);
            if placed.slot_anchor.is_some() {
                break;
            }
            at = placed.parent;
        }
        // Outermost first: the frame that reaches the slot of the innermost.
        let mut frame: Option<AnchorFrame> = None;
        for (depth, placed) in chain.iter().enumerate().rev() {
            let at_slot = placed.slot_anchor.or(frame);
            if depth == 0 {
                return at_slot;
            }
            frame = at_slot.map(|anchor| anchor.rebased(placed.placement));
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
            .placed_of(composer, id)
            .map_or(record.placed.placement, |placed| placed.placement);
        let region_anchor = self
            .inherited_anchor(composer, id)
            .map(|anchor| anchor.rebased(placement));
        let fresh = self.refresh_boundary(composer, id, Some(record), region_anchor, false, inputs);
        if let Some(fresh) = fresh {
            // The content that slots it placed it by the reach its record kept, and keeps
            // that placement until it is painted again (ADR-0442 §3).
            if let Refreshed::Repainted(repainted) = &fresh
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
    /// Returns how far the subtree's ink reaches in the content, which the
    /// parent keeps to leave the subtree out of a later paint that a clip
    /// hides it from (ADR-0411).
    fn paint_subtree(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> Reach {
        ensure_stack(|| self.paint_subtree_impl(composer, node_id, site, inputs))
    }

    /// Fills `patches` with the effect-layer replacements `record`'s content
    /// needs this frame and returns the nodes whose requests they serve, or
    /// `None` when one of them cannot be expressed as a patch.
    ///
    /// Walks the nodes whose own effect layers this content holds and rebuilds
    /// those of them that asked for a composited-layer update, through the
    /// same [`own_effect_layers`] the paint walk uses. Everything else in the
    /// content is kept untouched.
    ///
    /// Returns `None`, meaning "repaint instead", when a node's effect
    /// layers no longer have the same SHAPE they were recorded with: a
    /// different count, or a different layer kind at the same position. Both
    /// are structural changes a patch cannot express (an alpha crossing out of
    /// the layered range drops its layer entirely), and both are correctly
    /// served by a repaint.
    ///
    /// A target that owns no effect in this content cannot be served by a
    /// patch either: its effect layers did not exist when the content was
    /// recorded. A childless `RenderRotatedBox` is a real caller of that
    /// branch: its setter reports `COMPOSITED_LAYER_UPDATE` for a same-parity
    /// turn change whether or not it has a child, while `paint_effects`
    /// returns no transform without one. An empty patch reported as `Some`
    /// would keep the stale content and strand the node's own flag.
    ///
    /// A target whose `paint_effects`, or the resolution of a
    /// `PaintClip::PathTarget` it reports, panics is caught into `caught`
    /// and answers `None` too (ADR-0478 §2): the repaint of the boundary finds
    /// it caught and fills its box without calling its paint again, and paints
    /// every other target with its current effects.
    fn layer_patches_for(
        &self,
        record: &BoundaryRecord,
        targets: &[RenderId],
        patches: &mut Vec<(EntryIndex, Effect)>,
        caught: &mut caught::CaughtPaints,
    ) -> Option<SmallVec<[RenderId; 2]>> {
        if targets.iter().any(|target| {
            !record
                .effect_slots()
                .iter()
                .any(|(owner, _)| owner == target)
        }) {
            return None;
        }
        patches.clear();
        // Nodes whose request this patch serves, cleared by `run_paint` only
        // once the frame commits: the walk can still unwind after this point.
        let mut consumed: SmallVec<[RenderId; 2]> = SmallVec::new();
        // In record order, so a target resolves in the sequence a full
        // repaint's paint walk would visit it in.
        for (render_id, slots) in record.effect_slots() {
            let render_id = *render_id;
            let Some(node) = self.render_tree.get(render_id) else {
                // The node is gone but its layers are still in the content.
                // Nothing asked for an update, so keeping them is what a clean
                // frame would do anyway.
                continue;
            };
            if !node.needs_composited_layer_update() {
                continue;
            }
            // A node the pass caught already is not asked again: the repaint
            // fills it.
            if caught.caught(render_id) {
                return None;
            }
            let mut fresh = SmallVec::<[Effect; 3]>::new();
            let built = flui_foundation::panic::catch(|| {
                own_effect_layers(node.paint_effects(), slots.origin, &mut fresh);
            });
            if let Err(panic) = built {
                // Recorded first: what the build left drops contained after.
                caught.catch(
                    self,
                    render_id,
                    node.kind(),
                    PaintPanicSite::LayerUpdate,
                    panic,
                );
                flui_foundation::panic::drop_contained(fresh);
                return None;
            }
            if fresh.len() != slots.indices.len() {
                return None;
            }
            for (&index, layer) in slots.indices.iter().zip(fresh) {
                let Some(recorded) = record.content.effect_layer(index) else {
                    debug_assert!(false, "BUG: an effect slot names no effect of its content");
                    return None;
                };
                // Under the fixed order `own_effect_layers` emits (opacity,
                // clip, transform), the count check plus this per-position
                // kind compare is a complete shape check.
                if std::mem::discriminant(layer.as_layer()) != std::mem::discriminant(recorded) {
                    return None;
                }
                patches.push((index, layer));
            }
            consumed.push(render_id);
        }
        Some(consumed)
    }

    /// Body of [`Self::paint_subtree`]; split out so every recursion
    /// level enters through the [`ensure_stack`] probe.
    fn paint_subtree_impl(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        site: PaintSite,
        inputs: &PaintInputs<'_>,
    ) -> Reach {
        let PaintSite {
            origin,
            anchor,
            placed_as_before,
            cull,
            edge,
        } = site;
        let Some(render_node) = self.render_tree.get(node_id) else {
            return Reach::Nothing;
        };
        // Reached, whatever happens below: the early returns for skip-paint,
        // pending layout and invisible slivers are all decisions the descent
        // MADE about this node, not evidence it never got here.
        //
        // Recorded only for QUEUED nodes. The residue scan never asks about
        // anything else, and paint is a full-tree descent every frame — an
        // unconditional insert would cost a hash write per render object per
        // frame to answer a question about a handful of ids.
        if inputs.dirty_set.contains(&node_id) {
            composer.work.visited.insert(node_id);
        }

        let is_repaint_boundary = render_node.is_repaint_boundary();

        // Boundary status has TWO readers and they must not disagree. Paint (here)
        // asks the trait live; the scheduler's `owns_retained_layer`, the
        // compositing-bits walk, and `laid_out`'s paint marking all read the
        // cached FLAG, which is bootstrapped once at insert and never re-synced.
        //
        // While every production `is_repaint_boundary()` returns a literal
        // constant they agree trivially. A dynamic one — say an opacity object
        // whose boundary status follows whether it always needs compositing —
        // desyncs them, and fails in two directions at once: inert on the fast
        // path (a fade mounting at an endpoint bootstraps `false` and stays
        // there), and CORRUPTING on relayout (paint pushes a boundary layer and
        // stores a capture, but flag-gated `laid_out` never marks it needs-paint,
        // so the next frame grafts a stale capture over new geometry).
        //
        // Avoiding this needs the flag re-synced at the same moment
        // `mark_needs_compositing_bits_update` fires; this assert is what
        // makes walking into the trap loud instead of silent. Issue #995.
        debug_assert_eq!(
            is_repaint_boundary,
            render_node.is_repaint_boundary_flag(),
            "BUG: repaint-boundary flag and trait answer disagree for {node_id:?} -- \
             the flag is insert-time configuration and is not re-synced, so a \
             render object whose is_repaint_boundary() varies at runtime silently \
             corrupts retained layers (issue #995). Re-sync the flag where the \
             status changes, beside mark_needs_compositing_bits_update."
        );

        // Borrowed, not copied: `&self` keeps the tree immutable for the walk.
        let child_ids = render_node.children();
        // The generation this node's most recent layout stamped onto the
        // children it laid out; a child carrying anything else was not part of
        // that pass and is skipped at the splice below.
        let parent_generation = render_node.layout_generation();

        // Written unconditionally PRE-paint:
        // a node flipping boundary→non-boundary leaves exactly one
        // `WAS_REPAINT_BOUNDARY=true` trail for the next compositing
        // walk's lost-boundary branch.
        render_node.set_was_repaint_boundary(is_repaint_boundary);

        // Read before the flags clear: a node that owes no paint work and is
        // painted where it was keeps the recordings of the chunks it paints
        // again unread; any other keeps one only when its run draws as the
        // previous one (ADR-0304 §2). Layout marks paint on its dirty roots and
        // boundaries alone, so a node that laid out owes paint too. Both flags
        // are taken here, on every node reached, so they speak of what
        // happened since this paint; either one may have moved the node's
        // children.
        let laid_out = render_node.take_laid_out_since_paint();
        let paint_changed = render_node.take_paint_changed();
        let owes_paint = laid_out
            || paint_changed
            || render_node.needs_paint()
            || render_node.needs_composited_layer_update();
        // What changed of the node itself since its last paint, not below it:
        // a layout of it, a paint mark of it, a composited-layer update of it.
        // An update of the node's own effects can bring or take a transform,
        // which opens or closes the cull below it (ADR-0411 §2) and with that
        // where a parent of several children cuts its runs: the paints below
        // are not clean, as below a node that moved its children.
        let own_invalidation =
            laid_out || paint_changed || render_node.needs_composited_layer_update();

        // Clear BEFORE paint so the post-paint check catches a paint
        // body that marks its own node dirty (paint-must-not-redirty).
        render_node.clear_needs_paint();
        // A repaint rebuilds this node's effect layers from current properties
        // anyway, so it subsumes any pending layer-property update. RECORDED
        // rather than cleared, and cleared by `run_paint` only once the frame
        // commits: the pass can still unwind (a `tracing` subscriber), and that
        // path keeps both the dirty queue and the recorded update targets for
        // the retry. Clearing here would leave the retry with a boundary that
        // no longer needs paint, reclassified as update-only, whose target is
        // no longer flagged, so it would graft the pre-error capture unpatched.
        //
        // Recorded before the early returns below: a node skipped for layout,
        // or filled for a paint that panicked, must not strand the request
        // either.
        if render_node.needs_composited_layer_update() {
            composer.work.consumed_updates.push(node_id);
        }

        // Fully transparent subtree: skip recording entirely. Children
        // keep whatever dirty flags they carry; the residue scan in
        // run_paint clears them with a warning.
        // Uses `skip_paint()` rather than `effects.opacity`'s alpha being
        // `Some(0)` so that `paint_effects()`'s opacity field only controls
        // layer-emission; the skip-paint decision is a separate, explicit
        // contract (a fully transparent opacity paints nothing).
        // What it would draw is not known, and it may start drawing on a
        // composited-layer update, which marks nothing above it: the subtree
        // is never left out for a clip.
        if render_node.skip_paint() {
            return Reach::Pinned;
        }

        // A node that still needs layout must not paint stale geometry.
        // Layout runs before paint in the pipeline, so this guards descendant-error and partial-frame
        // paths where a poisoned layout left the flag set.
        if render_node.needs_layout() {
            return Reach::Pinned;
        }

        // Sliver visibility cull: a sliver with zero paint extent
        // (`!visible`) paints nothing and splices no children. The gate lives here, in
        // the driver — next to the sliver hit-test extent gate — so sliver
        // objects no longer cache `geometry` just to short-circuit their
        // own `paint`. Box nodes (`geometry_sliver() == None`) are never
        // culled here. Same dirty-residue handling as the `alpha == 0`
        // skip above.
        // A sliver becomes visible only through a layout, which the walk
        // reads from its flags.
        if render_node.geometry_sliver().is_some_and(|g| !g.visible) {
            return Reach::Nothing;
        }

        // A node whose paint panicked is painted again only for an
        // invalidation of its own (ADR-0478 §3): a paint mark of it
        // (`commit_needs_paint` sets `PAINT_CHANGED` on the node it marks), a
        // layout of it, or a composited-layer update of it. `needs_paint` alone
        // does not retry: a descendant's mark sets it on every node up to the
        // boundary, and a sibling's repaint walks every inline node of its
        // boundary. The decision stands here, after the node's flags were taken
        // and cleared and a pending layer update was recorded as consumed above:
        // a node skipped with `NEEDS_PAINT` still set would refuse its own next
        // mark by the scheduler's idempotence rule, and never be painted again.
        // A later reach of the same pass follows what the first came to, since
        // the first spent the node's flags: a node the pass caught is filled
        // and its paint is not called again, and a poisoned node that painted
        // is painted again, though the table still holds it until the commit.
        // After a pass that unwound, which spent the flags of the nodes it
        // reached and committed nothing, a poisoned node is painted again: its
        // own invalidation may have been spent there.
        let hole = match composer.work.caught.status(node_id) {
            Some(PassPaint::Caught) => true,
            Some(PassPaint::Recovered) => false,
            None => {
                self.paint_poison.contains(node_id) && !own_invalidation && composer.after_commit()
            }
        };
        if hole {
            return self.paint_hole(composer, node_id, render_node, origin, child_ids.len());
        }

        // Record the node's fragment. paint_raw sees ONLY the recorder and
        // the node's text source (sans-IO): no tree access, no layer access,
        // no recursion.
        //
        // `paint_effects()` is read HERE, inside the same containment, behind
        // the same three gates as `paint_raw` itself:
        //
        // (a) a gated-out node (fully transparent, still needing layout, or
        //     a culled sliver) never builds a descriptor it will not use.
        //     That matters because a node reached with `needs_layout` still
        //     set carries stale geometry -- its last committed size, or
        //     `Size::ZERO` if it has never been laid out -- so building its
        //     descriptor unconditionally would build it against a size this
        //     pass never computed;
        // (b) a panic in `paint_effects` -- or in the walk's
        //     `PaintClip::PathTarget` resolution inside `own_effect_layers`'s
        //     clip arm -- is caught as one in `paint_raw` is, and the node's
        //     box is filled (ADR-0478 §1). Building the own-effect layers in
        //     the SAME closure as `paint_raw` keeps one catch per node.
        //
        // A panic mid-closure can leave only the node's own interior-mutable
        // state (if it has any) torn: the closure borrows `render_node` (a
        // view over the `dyn RenderObject` state) and writes into the pass's
        // recorder, which `abandon` returns to where the node began. The node
        // is poisoned and not painted again until its own state changes.
        // The anchor this node and its subtree measure from: itself when it is
        // one, otherwise the one its parent passed down.
        let anchor = if render_node.is_paint_anchor() {
            Some(AnchorFrame {
                base: -origin,
                size: render_node.geometry_box().unwrap_or(Size::ZERO),
                local: true,
            })
        } else {
            anchor
        };
        let kind = render_node.kind();
        // The node records after its ancestors' unreplayed operations in the
        // pass's one recorder, and its children record after its own, so a
        // node that paints only its child allocates nothing. Its runs record
        // into the recorder's one canvas, which keeps the paints the nodes
        // before it interned.
        let recorder = &mut composer.work.recorder.0;
        recorder.begin(
            origin,
            self.device_pixel_ratio(),
            anchor.map(|frame| frame.at(origin)),
        );
        let own_effects = &mut composer.work.own_effects;
        debug_assert!(
            own_effects.is_empty(),
            "BUG: the last node took its effects"
        );
        // The node's text source: a loan it takes while painting records it
        // beside the nodes layout recorded, so a font change repaints it.
        let text = crate::pipeline::TextLender::new(
            self.text.cell(),
            &self.text_measurers,
            &self.text_sizing,
            crate::pipeline::RatioLender::new(self.device_pixel_ratio.get(), &self.ratio_readers),
        )
        .source(node_id);
        let painted = flui_foundation::panic::catch(|| {
            render_node.paint_raw(recorder, text, child_ids.len());
            let effects = render_node.paint_effects();
            let transforms = effects.transform.is_some() || effects.track.is_some();
            own_effect_layers(effects, origin, own_effects);
            transforms
        });
        // Whether the node draws under a transform of its own, which a
        // composited-layer update replaces without a paint.
        let own_transform = match painted {
            Ok(transforms) => transforms,
            Err(panic) => {
                // The panic is recorded before what the node left drops: a
                // destructor is user code, and one that panics is discarded
                // under containment rather than replacing the paint's panic.
                let effects = std::mem::take(&mut composer.work.own_effects);
                let recording = composer.work.recorder.0.abandon();
                composer
                    .work
                    .caught
                    .catch(self, node_id, kind, PaintPanicSite::Paint, panic);
                flui_foundation::panic::drop_contained((effects, recording));
                return self.paint_hole(composer, node_id, render_node, origin, child_ids.len());
            }
        };
        if self.paint_poison.contains(node_id) {
            composer.work.caught.recover(node_id);
        }
        let start = composer.work.recorder.0.end();
        let end = composer.work.recorder.0.ops_mut().len();
        composer.note_painted();
        // A paint that read its anchor recorded, and may have placed its
        // children, where the anchor is, which no flag of this node follows.
        // Read before the replay below, where each child's paint begins anew.
        let read_anchor = composer.work.recorder.0.anchor_read();
        let visit = composer.begin_visit(node_id, !owes_paint && placed_as_before && !read_anchor);
        let children_placed_as_before = placed_as_before && !own_invalidation && !read_anchor;

        debug_assert!(
            !render_node.needs_paint(),
            "paint-must-not-redirty: a render object marked ITSELF \
             needs-paint during its own paint; derive visual changes \
             from state read at paint time instead of re-marking",
        );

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
            composer.record_effect_layer(node_id, layer_id, origin);
        }
        composer.work.own_effects = own_effects;

        let mut painted_children = PaintedChildren::default();
        // Which slots this paint painted, to tell a child painted again.
        let mut painted_slots = PaintedSlots::default();
        // The group opacity of each scope the fragment has open, so a child painted inside
        // one (a flow delegate's `paint_child_with_opacity`) records what it is drawn at.
        let mut scope_opacity: SmallVec<[f64; 4]> = SmallVec::new();
        // How far the node's ink reaches, and what the clips its fragment has
        // open leave visible; each open scope keeps what was outside it.
        let mut reach = Reach::Nothing;
        let mut cull = if own_transform { Cull::Open } else { cull };
        // A transform of the node's own is replaced by a composited-layer
        // update without a paint, so no paint below it knows how wide a
        // device pixel is there.
        let mut edge = if own_transform {
            Edge::UNMEASURED
        } else {
            edge
        };
        let mut scopes: SmallVec<[(Reach, Cull, Edge, ScopeReach); 4]> = SmallVec::new();
        // A parent of one child is itself the subtree a clip hides.
        let leaves_out = child_ids.len() > 1;
        for at in start..end {
            // Taken out one at a time: a child painted below appends after
            // `end` and leaves the buffer as long as it found it.
            let Some(slot) = composer.work.recorder.0.ops_mut().get_mut(at) else {
                debug_assert!(false, "BUG: a child shortened its parent's fragment");
                break;
            };
            let op = std::mem::replace(slot, FragmentOp::Pop);
            // A child marker falls through to the loop below, the rest
            // replay here.
            let (slots, offset_override) = match op {
                FragmentOp::Run(list) => {
                    reach.add(Reach::of_run(list.damage_extent()));
                    composer.append_run(&visit, list);
                    continue;
                }
                // Ink that does not move with the node is not bounded by where
                // the node is: the subtree is painted at every place it is put.
                FragmentOp::Unplaced => {
                    reach.add(Reach::Unbounded);
                    continue;
                }
                FragmentOp::Push(scope) => {
                    let inside = ScopeReach::of(&scope, origin);
                    scopes.push((
                        std::mem::replace(&mut reach, Reach::Nothing),
                        cull,
                        edge,
                        inside,
                    ));
                    cull = inside.cull(cull);
                    // Follower hit-testing: capture the RenderId -> LayerId
                    // correlation as a near-free byproduct of pushing a
                    // Layer::Follower — `node_id` is already in scope from
                    // this fragment-op replay loop, and `push_layer` hands
                    // back the freshly-minted LayerId.
                    let is_follower = matches!(scope, FragmentScope::Follower(_));
                    scope_opacity.push(match &scope {
                        FragmentScope::Opacity(opacity) => opacity.alpha(),
                        _ => 1.0,
                    });
                    let layer_id = composer.push_layer(node_id, scope_layer(scope, origin));
                    if is_follower {
                        composer.record_follower_correlation(node_id, layer_id, origin);
                    }
                    continue;
                }
                FragmentOp::PushTransform(transform) => {
                    scopes.push((
                        std::mem::replace(&mut reach, Reach::Nothing),
                        cull,
                        edge,
                        ScopeReach::Transformed,
                    ));
                    cull = Cull::Open;
                    edge = edge.under(transform.matrix());
                    scope_opacity.push(1.0);
                    composer.push_layer(
                        node_id,
                        Effect::from(effect_layers::transform_layer(transform, origin)),
                    );
                    continue;
                }
                FragmentOp::Pop => {
                    if let Some((outside, outer_cull, outer_edge, scope)) = scopes.pop() {
                        let inside = scope.close(reach);
                        reach = outside;
                        reach.add(inside);
                        cull = outer_cull;
                        edge = outer_edge;
                    }
                    scope_opacity.pop();
                    composer.pop_layer();
                    continue;
                }
                FragmentOp::Children(slots) => (slots, None),
                FragmentOp::ChildAt { index, offset } => (index..index + 1, Some(offset)),
            };
            for index in slots {
                // A second paint of a child in the content is not where
                // its first one was, and neither is its subtree's.
                let repeated = painted_slots.paint(
                    &mut composer.work.painted_slots,
                    child_ids.len(),
                    painted_children.slots(),
                    index,
                );
                painted_children.push(PaintedChild {
                    slot: index,
                    opacity: scope_opacity.iter().product(),
                });
                let Some(&child_id) = child_ids.get(index) else {
                    debug_assert!(
                        false,
                        "fragment child marker {index} out of range ({} children) — \
                             PaintContext bounds-checks markers, so a mismatch means the \
                             tree changed during paint",
                        child_ids.len(),
                    );
                    continue;
                };
                let Some(child_node) = self.render_tree.get(child_id) else {
                    continue;
                };
                // Skip a child this pass did not lay out. Its committed
                // offset describes a pass that no longer holds (a lazy
                // sliver's out-of-band resident is the case that makes it
                // visible), and painting it there puts content where
                // nothing is. `parent_generation` is the parent's current
                // layout generation; a child it laid out was stamped with
                // that value at the layout commit.
                //
                // Hit-test and semantics read the same stamp: see
                // `RenderState::placed_generation`.
                if !child_node.was_placed_by(node_id, parent_generation) {
                    continue;
                }
                if child_node
                    .as_sliver()
                    .and_then(|entry| entry.state().geometry())
                    .is_some_and(|geometry| !geometry.visible)
                {
                    continue;
                }
                // Authoritative child position: RenderState.offset,
                // committed by the layout walk; paint_child_at
                // overrides it explicitly.
                let child_offset = offset_override.unwrap_or_else(|| child_node.offset());
                if child_node.is_repaint_boundary() {
                    // Left out when a clip open here hides its content whole (ADR-0442 §1).
                    reach.add(self.place_boundary(
                        composer,
                        child_id,
                        origin,
                        offset_override,
                        anchor,
                        (cull, edge),
                        inputs,
                    ));
                } else {
                    let child_origin = origin + child_offset;
                    // What a clip open here hides whole is left out of
                    // the content (ADR-0411), whether the child is
                    // painted to learn it or drew the same last time: a
                    // child that owes no paint work draws what it drew
                    // then, moved to where it is now. The mark seals this
                    // node's open run on both paths, so its chunks do
                    // not depend on which one was taken.
                    let mark = (leaves_out && cull != Cull::Open).then(|| composer.mark());
                    if mark.is_some()
                        && !child_node.owes_paint_work()
                        && let Some(hidden) =
                            composer
                                .work
                                .reach
                                .hidden(child_id, child_origin, cull, edge)
                    {
                        reach.add(hidden);
                        continue;
                    }
                    // Forgotten under every parent: a reach kept while the
                    // parent had several children is not the reach of a
                    // paint made while the child was its only one.
                    composer.work.reach.forget(child_id);
                    // Inline children paint in the parent's layer space,
                    // origin baked in, into pictures of their own.
                    let painted = self.paint_subtree(
                        composer,
                        child_id,
                        PaintSite {
                            origin: child_origin,
                            anchor,
                            placed_as_before: children_placed_as_before && !repeated,
                            cull,
                            edge,
                        },
                        inputs,
                    );
                    let painted = match mark {
                        Some(mark) => {
                            let kept = composer.work.reach.keep(child_id, child_origin, painted);
                            if !kept.hidden_by(cull, edge) {
                                kept
                            } else if composer.may_leave_out(&mark) {
                                composer.leave_out(mark);
                                kept
                            } else {
                                // It slotted a boundary that a clip open
                                // below it lets show: it stays, and is
                                // painted again each time to learn so.
                                composer.work.reach.forget(child_id);
                                Reach::Pinned
                            }
                        }
                        None => painted,
                    };
                    reach.add(painted);
                }
            }
        }
        // Every child returned to `end`; what is left is this node's
        // replayed operations. A pass that unwinds above leaves the rest for
        // the next pass's `clear`.
        let work = &mut *composer.work;
        painted_slots.release(&mut work.painted_slots);
        let ops = work.recorder.0.ops_mut();
        work.fragment_peak = work.fragment_peak.max(ops.len());
        ops.truncate(start);

        // The children that went down, in the order they lie over each other and at the
        // opacity of the scopes around them: what the input-region and presented walks
        // follow. Most parents paint every child first to last outside any scope; only the
        // rest keep their list, a parent that leaves children out included.
        if !child_ids.is_empty() {
            // A plain order is the absence of an entry: one is queued only
            // to record a list or to drop the one an earlier pass kept, so
            // the queue the pass keeps between frames does not grow with
            // every parent.
            if let Some(order) = painted_children.into_order(child_ids.len()) {
                composer
                    .work
                    .child_paint_orders
                    .push((node_id, Some(order)));
            } else if self.last_child_paint_orders.contains_key(&node_id) {
                composer.work.child_paint_orders.push((node_id, None));
            }
        }

        for _ in 0..effect_layers {
            composer.pop_layer();
        }

        debug_assert!(scopes.is_empty(), "BUG: a fragment's scopes are balanced");
        if own_transform {
            reach = reach.transformed();
        }
        // Where an anchored paint draws follows the anchor, not the node.
        if read_anchor {
            reach.add(Reach::Pinned);
        }
        reach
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
        recorder.begin(origin, self.device_pixel_ratio(), None);
        if let Some(rect) = hole_rect(render_node) {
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
            if let FragmentOp::Run(list) = op {
                reach.add(Reach::of_run(list.damage_extent()));
                composer.append_run(&visit, list);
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
    /// `origin` is the parent's accumulated origin in the current layer space
    /// and `anchor` the paint-anchor frame in force at the parent. A boundary
    /// whose content the clips open there (`clips`) hide whole is served and
    /// left out: it is not slotted, and the pass takes back what serving it
    /// did (ADR-0442 §1).
    #[expect(
        clippy::too_many_arguments,
        reason = "the slot's values a walk hands a child, as paint_subtree's PaintSite carries them"
    )]
    fn place_boundary(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        origin: Offset,
        offset_override: Option<Offset>,
        anchor: Option<AnchorFrame>,
        clips: (Cull, Edge),
        inputs: &PaintInputs<'_>,
    ) -> Reach {
        ensure_stack(|| {
            self.place_boundary_impl(
                composer,
                child_id,
                origin,
                offset_override,
                anchor,
                clips,
                inputs,
            )
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the slot's values a walk hands a child, as paint_subtree's PaintSite carries them"
    )]
    fn place_boundary_impl(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        child_id: RenderId,
        origin: Offset,
        offset_override: Option<Offset>,
        anchor: Option<AnchorFrame>,
        (cull, edge): (Cull, Edge),
        inputs: &PaintInputs<'_>,
    ) -> Reach {
        let Some(child_node) = self.render_tree.get(child_id) else {
            return Reach::Nothing;
        };
        let computed = origin + offset_override.unwrap_or_else(|| child_node.offset());
        let committed = self.boundary_records.get(&child_id);
        // Non-finite geometry is never published (ADR-0054): the boundary stays
        // where its slot last put it, at its parent's origin when it has never
        // been placed, and its record holds that placement, so the next frame
        // finds nothing to move.
        let placement = if computed.is_finite() {
            computed
        } else {
            tracing::warn!(
                boundary = child_id.as_u64(),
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
                |record| record.placed.placement,
            )
        };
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
                            && reach_at(record.reach).hidden_by(cull, edge)
                });
            let refreshed = self.refresh_boundary(
                composer,
                child_id,
                committed,
                region_anchor,
                unsettled,
                inputs,
            );
            let node = match &refreshed {
                Some(Refreshed::Repainted(fresh)) => Some(fresh.node),
                Some(Refreshed::Patched { .. }) | None => committed.map(|record| record.node),
            };
            if let Some(refreshed) = refreshed {
                composer.stage_record(child_id, refreshed);
            }
            node
        };
        let reach = reach_at(composer.boundary_reach(self, child_id));
        if reach.hidden_by(cull, edge) {
            composer.take_back(self, served);
            return reach;
        }
        let Some(node) = node else {
            // Every serve stages a record or keeps a committed one, so a
            // served boundary has a node; one without stays out of the scene.
            return reach;
        };
        let placed = Placed {
            origin,
            offset_override,
            // A capture stores the frame only when the anchor is a node of the
            // region being painted; an inherited one is derived again from the
            // parent's record.
            slot_anchor: anchor.filter(|frame| frame.local),
            parent: composer.current_boundary(),
            placement,
            clipped: cull != Cull::Open,
        };
        composer.slot(child_id, node);
        let before = committed.filter(|record| record.node == node);
        if before.is_none_or(|record| record.placed.placement != placement) {
            composer.place(node, placement);
        }
        if before.is_none_or(|record| record.placed != placed) {
            composer.stage_placed(child_id, placed);
        }
        reach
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
    ) -> Option<Refreshed> {
        composer.mark_served(id);
        if inputs.dirty_set.contains(&id) {
            composer.work.visited.insert(id);
        }
        let update_targets = inputs.layer_updates.get(&id);
        let kept = committed.filter(|record| {
            !(repaint || record.stale || update_targets.is_none() && inputs.dirty_set.contains(&id))
        });
        if let Some(record) = kept {
            let targets = update_targets?;
            // Lent out of the composer while the patch is built; an unwind
            // leaves the composer a fresh one.
            let mut patches = std::mem::take(&mut composer.work.layer_patches);
            let served =
                self.layer_patches_for(record, targets, &mut patches, &mut composer.work.caught);
            let fresh = served.map(|consumed| {
                composer.work.consumed_updates.extend(consumed);
                if patches.is_empty() {
                    return None;
                }
                tracing::trace!(
                    boundary = id.as_u64(),
                    layers = patches.len(),
                    "paint: composited-layer update, content republished"
                );
                let rebuilt = patches.len() as u64;
                let content = composer
                    .writer
                    .with_effects(&record.content, patches.drain(..))
                    .expect("BUG: a layer patch names effects of the content it patches");
                composer.counts.layers_produced += rebuilt;
                composer.counts.layers_reused +=
                    (content.entries().len() as u64).saturating_sub(rebuilt);
                // The patched content keeps every slot of the one it replaces.
                composer
                    .work
                    .slotted
                    .extend(record.children.iter().map(|&(_, node)| node));
                composer.publish(record.node, Arc::clone(&content));
                Some(Refreshed::Patched {
                    content,
                    placed: record.placed,
                })
            });
            patches.clear();
            composer.work.layer_patches = patches;
            if let Some(fresh) = fresh {
                return fresh;
            }
        }
        // A stale record's paint was owed and never made: the residue scan
        // cleared the boundary's flag, so its chunks cannot be told apart
        // from clean ones and none is kept. Nor are those of one a take-back
        // unserved earlier in the pass: that serve cleared the flags of the
        // nodes it painted and its content was dropped (ADR-0442 §3).
        let previous = committed
            .filter(|record| !record.stale && !composer.retaken(id))
            .map(|record| &record.content);
        composer.begin_boundary(Some(id), previous);
        let reach = self.paint_subtree(
            composer,
            id,
            PaintSite::root(region_anchor, Edge::at(self.device_pixel_ratio())),
            inputs,
        );
        let build = composer.end_boundary();
        let node = match committed {
            Some(record) => record.node,
            None => composer.mint_node(),
        };
        let fresh = build.into_record(
            node,
            committed.map_or(Placed::UNPLACED, |record| record.placed),
            reach,
            composer.effect_slot_pool(),
        );
        composer.publish(node, Arc::clone(&fresh.content));
        Some(Refreshed::Repainted(fresh))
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
}

/// Where a node is painted in the content being built, and what the content has around it
/// there.
#[derive(Clone, Copy, Debug)]
struct PaintSite {
    /// The node's origin in the content's space.
    origin: Offset,
    /// The paint-anchor frame in force.
    anchor: Option<AnchorFrame>,
    /// Whether the node is painted where the content's previous paint painted it
    /// (ADR-0304 §2).
    placed_as_before: bool,
    /// What the clips open around the node leave visible (ADR-0411).
    cull: Cull,
    /// How far past a clip's edge ink still shares a device pixel with it here.
    edge: Edge,
}

impl PaintSite {
    /// The site of a content's root: at its origin, where it was, under no clip or transform of the
    /// content, where a device pixel is `edge` wide.
    fn root(anchor: Option<AnchorFrame>, edge: Edge) -> Self {
        Self {
            origin: Offset::ZERO,
            anchor,
            placed_as_before: true,
            cull: Cull::Open,
            edge,
        }
    }
}

/// The paint queue as one pass reads it.
struct PaintInputs<'a> {
    /// Every queued node: a boundary absent from it is clean.
    dirty_set: &'a FxHashSet<RenderId>,
    /// Boundaries queued only for composited-layer updates, with the nodes that
    /// asked.
    layer_updates: &'a FxHashMap<RenderId, SmallVec<[RenderId; 2]>>,
    /// Whether the frame node is repainted this pass.
    frame_dirty: bool,
}

impl PaintInputs<'_> {
    /// Whether the boundary `id` is queued for a repaint rather than only a
    /// composited-layer update.
    fn repaints(&self, id: RenderId) -> bool {
        self.dirty_set.contains(&id) && !self.layer_updates.contains_key(&id)
    }
}

/// The box a node whose paint panicked fills, in its own space: a box node's
/// committed size, or a sliver's paint extent along its axis across its
/// cross-axis extent. A sliver's paint space runs from its origin over its
/// paint extent in either axis direction: a reversed sliver flips its content
/// inside that extent. `None` when the box is empty or not finite, which no
/// frame publishes (ADR-0054).
fn hole_rect(node: &crate::storage::RenderNode) -> Option<flui_foundation::geometry::Rect> {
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
