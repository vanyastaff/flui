//! The raster side's report that tracks of a scene came to rest, delivered to the render objects
//! whose layers state them (ADR-0439 §6).
//!
//! The owner's boundary records are what it published, and each layer in their content names the
//! node that pushed it, so the nodes to tell are read off the layers that state a track, with no
//! list of tracked nodes kept beside the scene.

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_layer::TrackTime;
use smallvec::SmallVec;

use super::super::PipelineOwner;

impl PipelineOwner {
    /// Tells each render object a layer of which in the published scene carries a track settled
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
            for (owner, layer) in record.content.tracked_layers() {
                let rests = layer
                    .track_settles_at()
                    .is_some_and(|settles| at >= settles);
                if rests {
                    settled.push(owner);
                }
            }
        }
        settled.sort_unstable();
        settled.dedup();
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
