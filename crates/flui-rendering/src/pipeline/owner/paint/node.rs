//! One render object's turn in a walk of the paint phase: the flags and the gates it passes
//! ([`PipelineOwner::enter_node`]) and the fragment it records
//! ([`PipelineOwner::record_node`]). The walk that paints a subtree and the one that
//! only measures it take every node through both, so the two agree on what it draws.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Size};

use super::super::{PaintPanicSite, PipelineOwner};
use super::caught::PassPaint;
use super::composer::FragmentComposer;
use super::effect_layers::own_effect_layers;
use super::reach::Reach;
use super::{AnchorFrame, PaintInputs};
use crate::storage::RenderNode;

/// What a walk does with a node it reached.
#[derive(Clone, Copy, Debug)]
pub(super) enum Entered {
    /// Nothing is recorded: the node draws nothing, or what it would draw is not known.
    Passed(Reach),
    /// Its box is filled: its paint panicked.
    Hole,
    /// It records its fragment.
    Records(Owed),
}

/// What happened to a node since it was last painted.
#[derive(Clone, Copy, Debug)]
pub(super) struct Owed {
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
pub(super) struct Recorded {
    pub(super) start: usize,
    pub(super) end: usize,
    /// Whether the node draws under a transform of its own, which a
    /// composited-layer update replaces without a paint.
    pub(super) own_transform: bool,
    /// Whether the paint read its anchor: it recorded, and may have placed its
    /// children, where the anchor is, which no flag of the node follows.
    pub(super) read_anchor: bool,
    /// The paint-anchor frame in force for the node's children.
    pub(super) anchor: Option<AnchorFrame>,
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
    ) -> Entered {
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

        let is_repaint_boundary = render_node.is_repaint_boundary();

        // Boundary status has TWO readers and they must not disagree. Paint (here)
        // asks the trait live; the scheduler's `owns_retained_layer`, the
        // compositing-bits walk, and `laid_out`'s paint marking all read the
        // cached FLAG, which is bootstrapped once at insert and never re-synced.
        //
        // While every production `is_repaint_boundary()` returns a literal
        // constant they agree trivially. A dynamic one (say an opacity object
        // whose boundary status follows whether it always needs compositing)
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
        // which opens or closes the cull below it (ADR-0490 §2) and with that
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
        // Its subtree draws nothing until its answer changes, which marks the
        // node for paint (`RenderObject::skip_paint`).
        if render_node.skip_paint() {
            return Entered::Passed(Reach::Nothing);
        }

        // A node that still needs layout must not paint stale geometry.
        // Layout runs before paint in the pipeline, so this guards descendant-error and partial-frame
        // paths where a poisoned layout left the flag set.
        if render_node.needs_layout() {
            return Entered::Passed(Reach::Pinned);
        }

        // Sliver visibility cull: a sliver with zero paint extent
        // (`!visible`) paints nothing and splices no children. The gate lives here, in
        // the driver, next to the sliver hit-test extent gate, so sliver
        // objects no longer cache `geometry` just to short-circuit their
        // own `paint`. Box nodes (`geometry_sliver() == None`) are never
        // culled here. Same dirty-residue handling as the `alpha == 0`
        // skip above.
        // A sliver becomes visible only through a layout, which the walk
        // reads from its flags.
        if render_node.geometry_sliver().is_some_and(|g| !g.visible) {
            return Entered::Passed(Reach::Nothing);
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
            return Entered::Hole;
        }
        Entered::Records(Owed {
            paint: owes_paint,
            own: own_invalidation,
        })
    }

    /// Records the fragment of `node_id` at `origin`, or `None` when its paint panicked: the
    /// panic is caught into the pass and the node's box is to be filled.
    ///
    /// The panic of a painter that read back the commands it drew is not the node's where the
    /// canvas only measures: the list it read lacks its texts, which a drawing's would not. It is
    /// not reported and poisons nothing, and the paint that follows calls the painter again.
    ///
    /// The layers of the node's own effects are left in the pass's scratch.
    pub(super) fn record_node(
        &self,
        composer: &mut FragmentComposer<'_, '_, '_>,
        node_id: RenderId,
        render_node: &RenderNode,
        origin: Offset,
        anchor: Option<AnchorFrame>,
        recorded_for: RecordedFor,
    ) -> Option<Recorded> {
        let children = render_node.children().len();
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
        let painted = flui_foundation::panic::catch(|| {
            render_node.paint_raw(recorder, text, children);
            let start = recorder.end();
            let effects = render_node.paint_effects();
            let transforms = effects.transform.is_some() || effects.track.is_some();
            own_effect_layers(effects, origin, own_effects);
            (start, transforms)
        });
        let poisoned = self.paint_poison.contains(node_id);
        // Whether the node draws under a transform of its own, which a
        // composited-layer update replaces without a paint.
        let (start, own_transform) = match painted {
            Ok(recorded) => {
                if poisoned {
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
                let blind = recording.drawn_blind;
                composer.let_go_of_all(node_id, recording);
                if recorded_for == RecordedFor::Paint || blind {
                    let site = PaintPanicSite::Paint;
                    composer.work.caught.catch(self, node_id, kind, site, panic);
                } else {
                    // The paint that follows calls a poisoned node again, though this walk spent
                    // the invalidation that asks for it.
                    if poisoned {
                        composer.work.caught.recover(node_id);
                    }
                    // The payload's destructor runs contained as it drops.
                    drop(panic);
                    tracing::debug!(
                        render_object = kind,
                        id = node_id.as_u64(),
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

        Some(Recorded {
            start,
            end,
            own_transform,
            read_anchor,
            anchor,
        })
    }

    /// The child in `slot` of `parent` as a paint of it shows it, or `None` when there is
    /// none to show: the child left the tree, stands where the parent's last layout did
    /// not put it, or is a sliver out of view.
    pub(super) fn shown_child(
        &self,
        parent_id: RenderId,
        parent: &RenderNode,
        slot: usize,
    ) -> Option<(RenderId, &RenderNode)> {
        let children = parent.children();
        let Some(&child_id) = children.get(slot) else {
            debug_assert!(
                false,
                "fragment child marker {slot} out of range ({} children): \
                 PaintContext bounds-checks markers, so a mismatch means the \
                 tree changed during paint",
                children.len(),
            );
            return None;
        };
        let child = self.render_tree.get(child_id)?;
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
            return None;
        }
        let out_of_view = child
            .as_sliver()
            .and_then(|entry| entry.state().geometry())
            .is_some_and(|geometry| !geometry.visible);
        (!out_of_view).then_some((child_id, child))
    }
}
