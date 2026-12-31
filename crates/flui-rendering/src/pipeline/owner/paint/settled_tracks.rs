//! The raster side's report that tracks of a scene came to rest, delivered to the render objects
//! whose layers state them (ADR-0439 §6).
//!
//! The owner's boundary records are what it published, and each layer in their content names the
//! node that pushed it, so the nodes to tell are read off the layers that state a track, with no
//! list of tracked nodes kept beside the scene.

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;
use flui_layer::{BoundaryContent, TrackTime};
use smallvec::SmallVec;

use super::super::PipelineOwner;

/// What the raster side has reported of tracks at rest. It reports each settle time once, to the
/// nodes the scene shows then: one that was out of view hears of it when it comes back.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct SettledTracks {
    /// The latest tick reported: every track that settles by then has had its report.
    reported: Option<TrackTime>,
    /// The nodes the scene applied last brought back with such a track.
    unheard: SmallVec<[RenderId; 4]>,
}

impl SettledTracks {
    /// The scene shows `content` where it showed `before`, or nothing: a node that states a track
    /// in the new one alone, whose report has been made, is to hear of it. One that states it in
    /// both was told and keeps it, and telling it again at each of its repaints would never end.
    /// One that states another track still on its way hears when that one ends: a node that paints
    /// such a pair is in motion, as a wave that has grown and now fades, and needs no frame for it.
    pub(super) fn came_into_view(
        &mut self,
        before: Option<&BoundaryContent>,
        content: &BoundaryContent,
    ) {
        let Some(reported) = self.reported else {
            return;
        };
        for (owner, layer) in content.tracked_layers() {
            let rests = layer
                .track_settles_at()
                .is_some_and(|settles| settles <= reported);
            let was_shown =
                || before.is_some_and(|before| before.tracked_layers().any(|(id, _)| id == owner));
            let hears_later = || {
                content.tracked_layers().any(|(id, layer)| {
                    id == owner
                        && layer
                            .track_settles_at()
                            .is_some_and(|settles| settles > reported && settles != TrackTime::REST)
                })
            };
            if rests && !was_shown() && !hears_later() {
                self.unheard.push(owner);
            }
        }
    }
}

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
        self.settled_tracks.reported = self.settled_tracks.reported.max(Some(at));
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
        self.tell_settled(settled, at)
    }

    /// Tells the nodes that came back into view with a track whose report they missed, as
    /// [`Self::settle_tracks`] tells those in view.
    ///
    /// # Panics
    ///
    /// As [`Self::settle_tracks`].
    pub(in crate::pipeline::owner) fn tell_unheard_tracks(&mut self) {
        let unheard = std::mem::take(&mut self.settled_tracks.unheard);
        if let Some(at) = self.settled_tracks.reported
            && !unheard.is_empty()
        {
            self.tell_settled(unheard, at);
        }
    }

    fn tell_settled(&mut self, mut settled: SmallVec<[RenderId; 4]>, at: TrackTime) -> usize {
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
