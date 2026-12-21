//! Top-level scenes prepared ahead of the walk and recorded on the encode
//! worker while the walk records the rest of the frame (ADR-0432).
//!
//! The frame's buffers stay in graph order. Everything the replaying thread
//! encoded before the walk (the caller's opening commands, pending mipmaps,
//! the scenes' live surfaces) is finished into the first buffer; the scenes'
//! recordings follow it, in draw order; the walk's buffer comes next, then
//! whatever the caller encodes after the replay. A scene's composite, in the
//! walk, therefore reads a texture its recording finished writing, and its
//! live surfaces were written before the recording samples them. Scenes
//! inside a layer, a filter or another scene's surface are recorded in place
//! by the walk, as is every scene when no worker takes the recording.

use flui_foundation::panic::FirstPanic;
use smallvec::SmallVec;

use crate::{
    device::{
        encode_worker::{CAPACITY, SideRecording, Ticket},
        encoder::FrameEncoder,
    },
    error::Result,
    record::command_ir::DrawItem,
    replay::{GpuReplay, ReplayContext},
    resources::GpuResources,
};

use super::{ResolvedImage, SpatialPayload};

/// The scenes of one submit whose recordings went to the encode worker,
/// and where their buffers go in the frame.
#[derive(Default)]
pub(crate) struct ScenesAhead {
    tickets: SmallVec<[Ticket; CAPACITY]>,
    /// Each prepared scene's index in the walk's items and the image it
    /// resolves into, in item order.
    prepared: SmallVec<[(usize, ResolvedImage); CAPACITY]>,
    /// The position after the buffer that holds the scenes' live surfaces.
    position: Option<usize>,
}

impl ScenesAhead {
    /// The texture the scene at `index` of the walk's items was prepared
    /// into, if it was prepared ahead.
    pub(crate) fn take_prepared(&mut self, index: usize) -> Option<ResolvedImage> {
        let position = self.prepared.iter().position(|(at, _)| *at == index)?;
        Some(self.prepared.remove(position).1)
    }
}

impl GpuReplay {
    /// Prepares each top-level `Scene3d` of `items` and dispatches its
    /// recording, then finishes what the replaying thread encoded so far.
    /// Whatever it returns, the caller hands `ahead` to [`join_scenes_ahead`]
    /// once the walk is encoded, on every exit.
    pub(crate) fn prepare_scenes_ahead(
        &mut self,
        items: &mut [DrawItem],
        segment_pool: &mut crate::record::batches::SegmentPool,
        ctx: &mut ReplayContext<'_>,
        ahead: &mut ScenesAhead,
    ) -> Result<()> {
        // Nothing is held at a submit's start but what a submit that unwound
        // left behind.
        ctx.replay_resources
            .release_scene3d_live(0, ctx.resources.layer_texture_pool_mut());
        let any_scene = items.iter().any(|item| {
            matches!(item, DrawItem::Spatial(op)
                if op.draws_anything() && matches!(op.payload, SpatialPayload::Scene3d { .. }))
        });
        if !any_scene || !ctx.replay_resources.scene3d().parallel_encoding {
            return Ok(());
        }
        ctx.replay_resources
            .scene3d_mut()
            .encode_worker
            .discard_unjoined();
        let prepared = (|| {
            for (index, item) in items.iter_mut().enumerate() {
                let DrawItem::Spatial(op) = item else {
                    continue;
                };
                let Some(prepared) = self.prepare_spatial(op, Some(&mut *segment_pool), ctx)?
                else {
                    continue;
                };
                ahead.prepared.push((index, prepared.resolved));
                let Some(recording) = prepared.recording else {
                    continue;
                };
                let s3d = ctx.replay_resources.scene3d_mut();
                match s3d.encode_worker.dispatch(ctx.device, recording) {
                    Ok(ticket) => ahead.tickets.push(ticket),
                    Err(mut recording) => {
                        // No worker took it: recorded here, into the buffer
                        // the dispatched recordings follow.
                        recording.record(ctx.device, ctx.encoder);
                        s3d.spare_recordings.push(recording);
                    }
                }
            }
            Ok(())
        })();
        if !ahead.tickets.is_empty() {
            ahead.position = Some(ctx.encoder.split());
        }
        // Every buffer after the split runs after the recordings that sample
        // the live surfaces, so the walk may take them from the pool again.
        ctx.replay_resources
            .release_scene3d_live(0, ctx.resources.layer_texture_pool_mut());
        prepared
    }
}

/// Waits for the recordings `ahead` dispatched and places their buffers
/// after the live surfaces' buffer, in draw order, finishing the walk's own
/// buffer first so its encoding runs while the worker still records. A
/// recording that panicked is resumed once every other one is placed. The
/// textures of scenes the walk did not reach go back to the pool.
pub(crate) fn join_scenes_ahead(
    ahead: ScenesAhead,
    encoder: &mut FrameEncoder,
    resources: &mut GpuResources,
    replay_resources: &mut crate::replay::ReplayResources,
) {
    // A scene the walk never reached (it failed first) gives its texture
    // back: the frame that prepared it is discarded with its encoder.
    for (_, resolved) in ahead.prepared {
        resolved.give_back(resources.layer_texture_pool_mut());
    }
    let Some(mut position) = ahead.position else {
        return;
    };
    let _walk_end = encoder.split();
    let mut caught = FirstPanic::new();
    let s3d = replay_resources.scene3d_mut();
    for ticket in ahead.tickets {
        match s3d.encode_worker.join(ticket) {
            Ok(recorded) => {
                position = encoder.insert(position, recorded.commands, recorded.work);
                s3d.spare_recordings.push(recorded.recording);
            }
            Err(panic) => caught.record(panic.into_payload()),
        }
    }
    caught.resume();
}
