//! Composited-layer updates: the effect layers a render object asked to have rebuilt without a
//! paint (ADR-0447 §6).
//!
//! Each update of the queue is settled before the pass serves any boundary: as a patch of the
//! boundary's content, held until the boundary is served, or as a paint. A refusal found out only
//! where the boundary is served would come after the boundaries below it were served alone, and the
//! paint in its place would put them where the reach their records had says.

use std::ops::Range;

use flui_foundation::RenderId;
use flui_layer::EffectLayer;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::super::{PaintPanicSite, PipelineOwner};
use super::effect_layers::{OWN_EFFECTS, own_effect_layers};
use super::own_reach::OwnReach;
use super::records::BoundaryRecord;
use super::scratch::ComposerScratch;
use crate::pipeline::PaintKind;

/// What replaces a part of a boundary's content in place of a paint of the boundary.
#[derive(Debug)]
pub(super) enum ContentPatch {
    /// Effect layers, for a composited-layer update.
    Layers(LayerPatch),
    /// Chunks, for a paint of what changed alone ([`in_place`](super::in_place)): a range of the pass's
    /// `chunk_patches`.
    Chunks(Range<usize>),
}

/// The patch that serves a boundary's composited-layer update.
#[derive(Debug)]
pub(super) struct LayerPatch {
    /// Its layers among the pass's `layer_patches`.
    pub(super) layers: Range<usize>,
    /// The render objects whose requests it serves, among the pass's `patched`. `run_paint` clears
    /// their flags only once the frame commits: the walk can still unwind after the patch is
    /// built.
    pub(super) consumed: Range<usize>,
}

impl PipelineOwner {
    /// Fills `patches` with the patch of each boundary queued for composited-layer updates alone,
    /// the layers in `work`. A queued boundary that is not among them after it is painted.
    pub(super) fn settle_layer_updates(
        &self,
        work: &mut ComposerScratch,
        patches: &mut FxHashMap<RenderId, ContentPatch>,
    ) {
        for queued in self.scheduler.nodes_needing_paint() {
            let PaintKind::LayerUpdate(targets) = &queued.kind else {
                continue;
            };
            let Some(record) = self
                .boundary_records
                .get(&queued.id)
                .filter(|record| !record.stale)
            else {
                continue;
            };
            let (first, first_node) = (work.layer_patches.len(), work.patched.len());
            if self.layer_patch(record, targets, work).is_some() {
                let patch = LayerPatch {
                    layers: first..work.layer_patches.len(),
                    consumed: first_node..work.patched.len(),
                };
                patches.insert(queued.id, ContentPatch::Layers(patch));
            } else {
                work.layer_patches.truncate(first);
                work.patched.truncate(first_node);
            }
        }
    }

    /// Adds to the `layer_patches` of `work` the effect-layer replacements `record`'s content
    /// needs this frame and to its `patched` the nodes whose requests they serve.
    /// `None` when one of them cannot be expressed as a patch.
    ///
    /// Walks the nodes whose own effect layers this content holds and rebuilds
    /// those of them that asked for a composited-layer update, through the
    /// same [`own_effect_layers`] the paint walk uses. Everything else in the
    /// content is kept untouched.
    ///
    /// Returns `None`, meaning "repaint instead", when a node's effect
    /// layers no longer have the same SHAPE they were recorded with: a
    /// different count, a different layer kind at the same position, or
    /// another [`OwnReach`]. The first two are structural changes a patch
    /// cannot express (an alpha crossing out of the layered range drops its
    /// layer entirely), and the last is what the paint decided the cull under
    /// the node and its reach by (ADR-0447 §6). A repaint serves each.
    ///
    /// A target that owns no effect in this content cannot be served by a
    /// patch either: its effect layers did not exist when the content was
    /// recorded. A childless `RenderRotatedBox` is a real caller of that
    /// branch: a change between its two odd turns marks `COMPOSITED_LAYER_UPDATE`
    /// whether or not it has a child, while `paint_effects`
    /// returns no transform without one. An empty patch reported as `Some`
    /// would keep the stale content and strand the node's own flag.
    ///
    /// A target whose `paint_effects`, or the resolution of a
    /// `PaintClip::PathTarget` it reports, panics is caught into the pass
    /// and answers `None` too (ADR-0478 §2): the repaint of the boundary finds
    /// it caught and fills its box without calling its paint again, and paints
    /// every other target with its current effects.
    fn layer_patch(
        &self,
        record: &BoundaryRecord,
        targets: &[RenderId],
        work: &mut ComposerScratch,
    ) -> Option<()> {
        // The targets no effect of this content is of. One pass over the content's nodes takes
        // the others out: a content of a thousand fading nodes has a thousand of each.
        let without_effect = &mut work.unpatched;
        without_effect.clear();
        without_effect.extend(targets);
        for (owner, _) in record.effect_slots() {
            if without_effect.is_empty() {
                break;
            }
            without_effect.remove(owner);
        }
        if !without_effect.is_empty() {
            return None;
        }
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
            if work.caught.caught(render_id) {
                return None;
            }
            let mut fresh = SmallVec::<[EffectLayer; OWN_EFFECTS]>::new();
            let built = flui_foundation::panic::catch(|| {
                if let Some(effects) = node.paint_effects() {
                    own_effect_layers(effects, slots.origin, node.laid_out_size(), &mut fresh);
                }
            });
            if let Err(panic) = built {
                // Recorded first: what the build left drops contained after.
                work.caught.catch(
                    self,
                    render_id,
                    node.kind(),
                    PaintPanicSite::LayerUpdate,
                    panic,
                );
                flui_foundation::panic::drop_contained(fresh);
                return None;
            }
            // The last paint left children out, cut its runs and bounded the node by what these
            // effects do with ink: only a paint decides again.
            if fresh.len() != slots.indices.len() || OwnReach::of(&fresh) != slots.reach {
                return None;
            }
            for (&index, layer) in slots.indices.iter().zip(fresh) {
                let Some(recorded) = record.content.effect_layer(index) else {
                    debug_assert!(false, "BUG: an effect slot names no effect of its content");
                    return None;
                };
                // Under the fixed order `own_effect_layers` emits (opacity,
                // clip, filter, transform), the count check plus this per-position
                // kind compare is a complete shape check.
                if std::mem::discriminant(layer.as_layer()) != std::mem::discriminant(recorded) {
                    return None;
                }
                work.layer_patches.push(Some((index, layer)));
            }
            work.patched.push(render_id);
        }
        Some(())
    }
}
