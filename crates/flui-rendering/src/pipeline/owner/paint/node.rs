//! One render object's turn in a walk of the paint phase: the flags and the gates it passes
//! ([`PipelineOwner::enter_node`]) and the fragment it records
//! ([`PipelineOwner::record_node`]). The walk that paints a subtree and the one that
//! only measures it take every node through both, so the two agree on what it draws.

use std::rc::Rc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_foundation::work_track::{OpenWork, SubjectKey, WorkKind, WorkTrack};

use super::super::{PaintPanicSite, PipelineOwner};
use super::caught::PassPaint;
use super::composer::FragmentComposer;
use super::effect_layers::own_effect_layers;
use super::own_reach::OwnReach;
use super::reach::Reach;
use super::{PaintInputs, PaintSite};
use crate::constraints::SliverGeometry;
use crate::context::FragmentOp;
use crate::storage::RenderNode;

/// What a walk does with a node it reached.
#[derive(Clone, Copy, Debug)]
pub(super) enum NodeStep {
    /// Nothing is recorded: the node draws nothing, or what it would draw is not known.
    Passed(Reach),
    /// Its box is filled: its paint panicked.
    Hole,
    /// It records its fragment.
    Records(NodeChanges),
}

/// What happened to a node since it was last painted.
#[derive(Clone, Copy, Debug)]
pub(super) struct NodeChanges {
    /// Whether it owed paint, for itself or for a node below it.
    pub(super) paint: bool,
    /// Whether the node itself changed: a layout of it, a paint mark of it, a
    /// composited-layer update of it.
    pub(super) own: bool,
}

/// What the fragment of a node is recorded for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordedFor {
    /// To be drawn into the content.
    Paint,
    /// To learn how far it reaches: its runs are kept as their extents alone.
    Measure,
}

/// The fragment a node recorded, in the pass's buffer of operations.
#[derive(Clone, Copy, Debug)]
pub(super) struct RecordedFragment {
    pub(super) start: usize,
    pub(super) end: usize,
    /// What the walk reads of the node's own effects.
    pub(super) own: OwnReach,
    /// Whether the paint read its anchor: it recorded, and may have placed its
    /// children, where the anchor is, which no flag of the node follows.
    pub(super) read_anchor: bool,
    /// Where the node's drawing and its children are painted: its site with the node's own move,
    /// and with the frame of the node where it is a paint anchor.
    pub(super) inside: PaintSite,
}

impl PipelineOwner {
    /// Takes the flags of `node_id`, which a walk reached, and decides what the walk
    /// does with it.
    pub(super) fn enter_node(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        render_node: &RenderNode,
        inputs: &PaintInputs<'_>,
    ) -> NodeStep {
        // Reached, whatever happens below: the early returns for skip-paint,
        // pending layout and invisible slivers are all decisions the descent
        // MADE about this node, not evidence it never got here.
        //
        // Recorded only for QUEUED nodes. The residue scan never asks about
        // anything else, and paint is a full-tree descent every frame, and an
        // unconditional insert would cost a hash write per render object per
        // frame to answer a question about a handful of ids.
        if inputs.dirty_set.contains(&node_id) {
            composer.work.visited.insert(node_id);
        }

        let is_repaint_boundary = render_node.is_repaint_boundary_flag();

        // Boundary status has two readers, and they must not disagree: paint, here, reads the
        // flag set once at insert; in debug builds we assert it matches the trait answer. An
        // object whose answer varied would paint a boundary layer and store a capture that no
        // mark reaches, and the next frame would graft it over new geometry (issue #995).
        debug_assert_eq!(
            render_node.is_repaint_boundary(),
            is_repaint_boundary,
            "BUG: repaint-boundary flag and trait answer disagree for {node_id:?} -- \
             the flag is insert-time configuration and is not re-synced, so a \
             render object whose is_repaint_boundary() varies at runtime silently \
             corrupts retained layers (issue #995). Re-sync the flag where the \
             status changes."
        );

        // From here on the marks below a boundary stop at it: this paint gives it output of
        // its own.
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
        // What changed of the node itself since its last paint, not below it:
        // a layout of it, a paint mark of it, a composited-layer update of it.
        // An update of the node's own effects can bring or take a transform,
        // which opens or closes the cull below it (ADR-0490 §2) and with that
        // where a parent of several children cuts its runs: the paints below
        // are not clean, as below a node that moved its children.
        let own_invalidation =
            laid_out || paint_changed || render_node.needs_composited_layer_update();
        let owes_paint = own_invalidation || render_node.needs_paint();
        // A change of the node itself unsettles every block under it; a mark from below unsettled
        // its child's slot as it walked up, before any pass could spend the flags.
        if own_invalidation {
            composer.work.reach.blocks.unsettle(node_id);
        }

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

        // A node that still needs layout must not paint stale geometry.
        // Layout runs before paint in the pipeline, so this guards descendant-error and partial-frame
        // paths where a poisoned layout left the flag set.
        if render_node.needs_layout() {
            return NodeStep::Passed(Reach::Pinned);
        }

        // Sliver visibility cull: a sliver with zero paint extent and none in the cache
        // paints nothing and splices no children. One laid out past the edge is reached only where it
        // may come into view ([`Sight::PastTheEdge`]). The gate lives here, in
        // the driver, next to the sliver hit-test extent gate, so sliver
        // objects no longer cache `geometry` just to short-circuit their
        // own `paint`. Box nodes (`geometry_sliver() == None`) are never
        // culled here. Same dirty-residue handling as the `alpha == 0`
        // skip above.
        // A sliver becomes visible only through a layout, which the walk
        // reads from its flags.
        if render_node
            .geometry_sliver()
            .is_some_and(|geometry| !geometry.visible && !is_past_the_edge(&geometry))
        {
            return NodeStep::Passed(Reach::Nothing);
        }

        // A node whose paint panicked is painted again only for an
        // invalidation of its own (ADR-0478 §3): a paint mark of it
        // (`commit_needs_paint` sets `PAINT_CHANGED` on the node it marks), a
        // layout of it, or a composited-layer update of it. `needs_paint` alone
        // does not retry: a descendant's mark sets it on every node up to the
        // boundary, and the paint of that boundary walks each of them. The decision
        // stands here, after the node's flags were taken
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
            return NodeStep::Hole;
        }
        // Fully transparent subtree: skip recording entirely. Children
        // keep whatever dirty flags they carry; the residue scan in
        // `run_paint` lets go of them.
        // Uses `skip_paint()` rather than `effects.opacity`'s alpha being
        // `Some(0)` so that `paint_effects()`'s opacity field only controls
        // layer-emission; the skip-paint decision is a separate, explicit
        // contract (a fully transparent opacity paints nothing).
        // Its subtree draws nothing until its answer changes, which marks the
        // node for paint (`RenderObject::skip_paint`).
        //
        // Asked behind the gates above, at the size of a layout, and of no node whose box is
        // filled: a panic of the answer is one of the node's paint (ADR-0478 §1).
        match flui_foundation::panic::catch(|| render_node.skip_paint()) {
            Ok(true) => {
                if self.paint_poison.contains(node_id) {
                    composer.work.caught.recover(node_id);
                }
                return NodeStep::Passed(Reach::Nothing);
            }
            Ok(false) => {}
            Err(panic) => {
                let (kind, site) = (render_node.kind(), PaintPanicSite::Paint);
                composer.work.caught.catch(self, node_id, kind, site, panic);
                return NodeStep::Hole;
            }
        }
        NodeStep::Records(NodeChanges {
            paint: owes_paint,
            own: own_invalidation,
        })
    }

    /// Records the fragment of `node_id` at `site`, or `None` when its paint panicked: the
    /// panic is caught into the pass and the node's box is to be filled.
    ///
    /// The panic of a painter that read back the commands it drew is not the node's where the
    /// canvas only measures: the list it read lacks its texts, which a drawing's would not. It is
    /// not reported and poisons nothing, and the paint that follows calls the painter again.
    ///
    /// The layers of the node's own effects are left in the pass's scratch.
    /// They are placed where the node lies, and what they hold where its own move puts it
    /// ([`RenderObject::own_move`](crate::traits::RenderObject::own_move)), as inside the
    /// transform layer the move stands for.
    pub(super) fn record_node(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        render_node: &RenderNode,
        site: PaintSite,
        recorded_for: RecordedFor,
    ) -> Option<RecordedFragment> {
        let children = render_node.children().len();
        // Most nodes of a page place their children and draw nothing: their picture is known before
        // a call, so none is made.
        if render_node.only_holds_children() {
            return Some(self.hold_children(composer, render_node, site, recorded_for));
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
        //     the SAME closure as `paint_raw` keeps one catch per node. Its
        //     last run is ended there too: a run its painter left unbalanced
        //     is told to a subscriber, or asserted against.
        //
        // A panic mid-closure can leave only the node's own interior-mutable
        // state (if it has any) torn: the closure borrows `render_node` (a
        // view over the `dyn RenderObject` state) and writes into the pass's
        // recorder, which `abandon` returns to where the node began. The node
        // is poisoned and not painted again until its own state changes.
        let kind = render_node.kind();
        // The node records after its ancestors' unreplayed operations in the
        // pass's one recorder, and its children record after its own, so a
        // node that paints only its child allocates nothing. Its runs record
        // into the recorder's one canvas, which keeps the paints the nodes
        // before it interned.
        let recorder = &mut composer.work.recorder.0;
        recorder.begin(
            site.origin,
            self.device_pixel_ratio(),
            None,
            recorded_for == RecordedFor::Measure,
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
        let work = if recorded_for == RecordedFor::Measure {
            None
        } else {
            open_paint_work(composer.work_track.as_deref(), kind)
        };
        let painted = flui_foundation::panic::catch(|| {
            let inside = site.inside(render_node);
            let anchor = inside.anchor.map(|frame| frame.at(inside.origin));
            recorder.move_to(inside.origin, anchor);
            render_node.paint_raw(recorder, text, children);
            let start = recorder.end();
            if let Some(effects) = render_node.paint_effects() {
                let size = render_node.laid_out_size();
                own_effect_layers(effects, site.origin, size, own_effects);
            }
            (start, OwnReach::of(own_effects), inside)
        });
        drop(work);
        let (start, own, inside) = match painted {
            Ok(recorded) => {
                // Of a paint: a measure calls no poisoned node.
                if self.paint_poison.contains(node_id) {
                    composer.work.caught.recover(node_id);
                }
                recorded
            }
            Err(panic) => {
                // Plain values of the framework: a clip target is resolved to its path by now.
                composer.work.own_effects.clear();
                // What the node left is let go of before the panic is told of, which runs a
                // subscriber's code: one that unwinds leaves no value of a caller's to drop here.
                let recording = composer.work.recorder.0.abandon();
                let paint_panics_too = recording.paint_panics_too;
                composer.let_go_of_all(node_id, recording);
                if paint_panics_too {
                    let site = PaintPanicSite::Paint;
                    composer.work.caught.catch(self, node_id, kind, site, panic);
                } else {
                    // The payload's destructor runs contained as it drops.
                    drop(panic);
                    tracing::debug!(
                        render_object = kind,
                        id = %node_id,
                        "a render object panicked on what it read of a measure; it is painted"
                    );
                }
                return None;
            }
        };
        let end = composer.work.recorder.0.ops_mut().len();
        // A paint that read its anchor recorded, and may have placed its
        // children, where the anchor is, which no flag of this node follows.
        // Read before the replay below, where each child's paint begins anew.
        let read_anchor = composer.work.recorder.0.anchor_read();

        debug_assert!(
            !render_node.needs_paint(),
            "paint-must-not-redirty: a render object marked ITSELF \
             needs-paint during its own paint; derive visual changes \
             from state read at paint time instead of re-marking",
        );

        Some(RecordedFragment {
            start,
            end,
            own,
            read_anchor,
            inside,
        })
    }

    /// The fragment of a node that draws nothing itself: its children, where the layout put them.
    fn hold_children(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        render_node: &RenderNode,
        site: PaintSite,
        recorded_for: RecordedFor,
    ) -> RecordedFragment {
        let track = self.paint_track(recorded_for);
        drop(open_paint_work(track.as_deref(), render_node.kind()));
        let ops = composer.work.recorder.0.ops_mut();
        let start = ops.len();
        let children = render_node.children().len();
        if children > 0 {
            ops.push(FragmentOp::Children(0..children));
        }
        RecordedFragment {
            start,
            end: ops.len(),
            own: OwnReach::Ink,
            read_anchor: false,
            inside: site,
        }
    }

    /// Where the paint of a node writes its event. A paint that only measures is no work of the frame,
    /// and writes none (ADR-0603 §2).
    fn paint_track(&self, recorded_for: RecordedFor) -> Option<Rc<WorkTrack>> {
        (recorded_for != RecordedFor::Measure)
            .then(|| self.work_track.upgrade())
            .flatten()
    }

    /// Where `parent` shows the child in a slot, painted at the offset given with it or at its own:
    /// its box in the space of `parent`.
    pub(super) fn box_of_child(
        &self,
        parent_id: RenderId,
        parent: &RenderNode,
        (slot, offset): (usize, Option<Offset>),
    ) -> Option<Rect> {
        let Sight::InView(_, child) = self.sight_of_child(parent_id, parent, slot) else {
            return None;
        };
        let at = offset.unwrap_or_else(|| child.offset());
        let there = Rect::from_origin_size(Point::ZERO, child.laid_out_size()?);
        Some(there.translate_offset(at))
    }

    /// Where the child in `slot` of `parent` is for a paint of it: out of sight when it left the
    /// tree, stands where the parent's last layout did not put it, or is a sliver out of view.
    pub(super) fn sight_of_child(
        &self,
        parent_id: RenderId,
        parent: &RenderNode,
        slot: usize,
    ) -> Sight<'_> {
        let children = parent.children();
        let Some(&child_id) = children.get(slot) else {
            debug_assert!(
                false,
                "fragment child marker {slot} out of range ({} children): \
                 PaintContext bounds-checks markers, so a mismatch means the \
                 tree changed during paint",
                children.len(),
            );
            return Sight::Nowhere;
        };
        let Some(child) = self.render_tree.get(child_id) else {
            return Sight::Nowhere;
        };
        // A child this pass did not lay out is skipped. Its committed
        // offset describes a pass that no longer holds (a lazy
        // sliver's out-of-band resident is the case that makes it
        // visible), and painting it there puts content where
        // nothing is. The parent's current layout generation is what a
        // child it laid out was stamped with at the layout commit.
        //
        // Hit-test and semantics read the same stamp: see
        // `RenderState::placed_generation`.
        if !child.was_placed_by(parent_id, parent.layout_generation()) {
            return Sight::Nowhere;
        }
        match child.as_sliver().and_then(|entry| entry.state().geometry()) {
            Some(geometry) if is_past_the_edge(&geometry) => Sight::PastTheEdge(child_id, child),
            Some(geometry) if !geometry.visible => Sight::Nowhere,
            _ => Sight::InView(child_id, child),
        }
    }
}

/// Opens the event of the paint of one `kind`, which is written when it drops.
fn open_paint_work<'t>(track: Option<&'t WorkTrack>, kind: &'static str) -> Option<OpenWork<'t>> {
    let track = track?;
    let subject = track.subject(SubjectKey::Kind(kind), kind, None);
    Some(track.open(WorkKind::Paint, subject))
}

/// Whether a sliver is laid out where its viewport does not show it, in the cache past an edge.
fn is_past_the_edge(geometry: &SliverGeometry) -> bool {
    !geometry.visible && geometry.paint_extent == 0.0 && geometry.cache_extent > 0.0
}

/// Where a child is for the paint of its parent.
pub(super) enum Sight<'a> {
    InView(RenderId, &'a RenderNode),
    /// A sliver laid out past the edge of its viewport: a track that scrolls the space may bring it
    /// into view, and the clips say how far.
    PastTheEdge(RenderId, &'a RenderNode),
    Nowhere,
}
