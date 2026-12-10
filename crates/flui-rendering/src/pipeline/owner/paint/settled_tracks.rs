//! The raster side's report that a scene came to rest, delivered to the render objects whose
//! layers state a track in it (ADR-0439 §6).
//!
//! The owner's boundary records are what it published: each node's own effect layers sit in its
//! boundary's content at the entries the record keeps, so the nodes to tell are found by
//! reading those layers, with no list of tracked nodes kept beside the scene.

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_layer::{Layer, TrackTime};
use smallvec::SmallVec;

use super::super::PipelineOwner;

impl PipelineOwner {
    /// Tells each render object whose own layer in the published scene carries a track settled
    /// at `at` ([`RenderObject::track_settled`](crate::traits::RenderObject::track_settled)),
    /// and applies the marks each answers. A track still moving at `at`, one a later frame
    /// stated since the report's scene, is left alone: a track is a function of time, so the
    /// report's tick alone says which tracks rest. Returns how many nodes were told.
    ///
    /// The render objects' hooks and the marks' wakes run contained: every node is told, and
    /// the first panic is resumed once all were.
    ///
    /// # Panics
    ///
    /// With the first panic of a hook or a mark, after every node was told.
    pub fn settle_tracks(&mut self, at: TrackTime) -> usize {
        debug_assert!(
            !self.scheduler.is_laying_out() && !self.scheduler.is_painting(),
            "settle_tracks during an active layout/paint phase: the walks hold borrows into the \
             slab"
        );
        let mut settled: SmallVec<[RenderId; 4]> = SmallVec::new();
        for record in self.boundary_records.values() {
            // A content that states no track holds no node to tell; one whose last track still
            // moves may hold one that rests.
            if record.content.tracks_settle_at().is_none() {
                continue;
            }
            for (owner, slots) in record.effect_slots() {
                let rests =
                    slots
                        .indices
                        .iter()
                        .any(|&index| match record.content.effect_layer(index) {
                            Some(Layer::Transform(layer)) => {
                                layer.track().is_some_and(|track| track.is_settled(at))
                            }
                            Some(Layer::Opacity(layer)) => {
                                layer.track().is_some_and(|track| track.is_settled(at))
                            }
                            _ => false,
                        });
                if rests && !settled.contains(owner) {
                    settled.push(*owner);
                }
            }
        }
        let mut first = FirstPanic::new();
        for &id in &settled {
            let Some(node) = self.render_tree.get_mut(id) else {
                continue;
            };
            let Some(impact) = first.contain(|| node.track_settled(at)) else {
                continue;
            };
            first.contain(|| self.apply_render_update_impact(id, impact));
        }
        first.resume();
        settled.len()
    }
}
