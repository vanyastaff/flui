//! The painter's side of the memory ledger (ADR-0461): the draw tick its
//! holders stamp, the one pass at a draw's end, the budget held at each
//! chunk boundary, and the pressure levels mapped onto the ledger's order.
//!
//! The holders are the painter's resources ([`GpuResources::memory_holders`])
//! and its own caches: the glyph atlas, the recording cache, the path cache,
//! the early-Z attachments, the gradient stops and the clip masks. One order
//! evicts across all of them: transient before cache, the entry the oldest
//! draw used first, never one the current draw used ([`evict_to`]).
//!
//! [`GpuResources::memory_holders`]: crate::resources::GpuResources::memory_holders

use std::sync::Arc;

use flui_foundation::EngineMemory;
use flui_foundation::memory::MemoryPressureLevel;

use super::FramePainter;
use crate::resources::memory::{
    Evicted, MemoryClass, MemoryHolder, MemoryLedger, evict_aged, evict_class, evict_to,
    evict_under_pressure,
};

impl FramePainter {
    /// Runs `pass` over the ledger and every holder of the painter.
    fn with_holders<R>(
        &mut self,
        pass: impl FnOnce(&mut MemoryLedger, &mut [&mut dyn MemoryHolder]) -> R,
    ) -> R {
        let (
            ledger,
            [
                layers,
                sample_attachments,
                buffers,
                uniforms,
                images,
                external_textures,
            ],
        ) = self.resources.memory_holders();
        let [luts, scenes, scene_images] = self.replay_resources.memory_holders();
        let mut holders: [&mut dyn MemoryHolder; 15] = [
            layers,
            sample_attachments,
            buffers,
            uniforms,
            images,
            external_textures,
            luts,
            scenes,
            scene_images,
            &mut self.glyph_atlas,
            &mut self.recording_cache,
            &mut self.batcher.path_cache,
            &mut self.replay.early_z,
            &mut self.replay.gradient_stops,
            &mut self.replay.clips.kept,
        ];
        pass(ledger, &mut holders)
    }

    /// Begins a draw of this painter: when `advance`, the ledger's tick
    /// advances; either way every holder stamps the entries it uses from now
    /// on with the ledger's tick, so a painter built in the middle of a turn
    /// draws at the turn's tick. A frame drawn alone advances; the executor
    /// advances once per turn, for all its windows.
    pub(crate) fn begin_draw_at(&mut self, advance: bool) {
        self.draw_memory_closed = false;
        self.sweep_memory();
        self.with_holders(|ledger, holders| {
            if advance {
                ledger.advance_tick();
            }
            let now = ledger.tick();
            for holder in holders.iter_mut() {
                holder.begin_draw(now);
            }
        });
    }

    /// Begins a draw that advances the ledger's tick: a painter a caller
    /// drives frame by frame.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn begin_draw(&mut self) {
        self.begin_draw_at(true);
    }

    /// Whether the draw's memory pass waits for the end of the executor's
    /// turn, after every window of the turn has drawn, rather than running
    /// at each frame's end.
    pub(crate) fn defer_memory_pass(&mut self, deferred: bool) {
        self.memory_pass_deferred = deferred;
    }

    /// What a frame's end owes the ledger, after its last submit: the glyph
    /// atlas closes its frame (ADR-0511 §2), and the memory pass runs unless the
    /// turn runs it once for all its windows.
    pub(crate) fn end_frame_memory(&mut self) {
        self.draw_memory_closed = true;
        // Once per frame and not per `render` pass: closed mid-frame, the
        // tiles an earlier pass of it read could go under a later one.
        self.glyph_atlas.end_frame();
        if self.memory_pass_deferred {
            self.sweep_memory();
        } else {
            self.memory_pass();
        }
    }

    /// Runs the frame-end memory work of a draw no frame of which ran it: a
    /// frame that ended before its content (no damage, occluded, refused)
    /// never reached `finish_frame`, and is still a draw whose entries age.
    /// A draw whose frame ran it closes no second atlas frame.
    pub(crate) fn close_draw_memory(&mut self) {
        if !self.draw_memory_closed {
            self.end_frame_memory();
        }
    }

    /// The draw's one memory pass, after its last submit: the entries past
    /// their age go, then the budget holds, and a draw that stays over it
    /// reports the overrun.
    pub(crate) fn memory_pass(&mut self) {
        self.sweep_memory();
        // A recording that samples a slot the repack freed misses at its next
        // splice, by the generation it holds.
        let _ = self.resources.texture_cache_mut().repack_atlas();
        let layer_pool = self.resources.layer_texture_pool_mut();
        self.replay.clips.kept.end_draw(layer_pool);
        self.with_holders(|ledger, holders| {
            let _ = evict_aged(ledger, holders);
            let budget = ledger.budget();
            let _ = evict_to(ledger, holders, budget);
            note_overrun(ledger, holders);
        });
        self.follow_eviction();
        self.fit_glyph_pages();
    }

    /// Holds the budget at a chunk boundary of the frame being recorded.
    ///
    /// The one order runs across every holder and takes no entry the current
    /// draw used: what the frame has drawn stays, and what it reuses is not
    /// built again. When only the current draw's entries are left over the
    /// budget, the frame runs over it and its report says by how much.
    pub(crate) fn hold_budget(&mut self) {
        // A pass of this frame may have submitted since the draw began, and
        // an entry dropped at insert may be read by it.
        self.sweep_memory();
        let evicted = self.with_holders(|ledger, holders| {
            let held = ledger.read(holders);
            let budget = ledger.budget();
            if held <= budget {
                return Evicted::default();
            }
            let evicted = evict_to(ledger, holders, budget);
            note_overrun(ledger, holders);
            evicted
        });
        if evicted.bytes > 0 {
            self.follow_eviction();
        }
    }

    /// Notes what a chunk boundary left of the whole, for a test to read.
    #[cfg(test)]
    pub(crate) fn note_chunk_boundary(&mut self) {
        self.with_holders(|ledger, holders| {
            let held = ledger.read(holders);
            ledger.note_held(held);
        });
    }

    /// Gives back memory the next frames can rebuild, for `level`, between
    /// frames, after the last submit.
    ///
    /// [`Moderate`](MemoryPressureLevel::Moderate) releases the transient
    /// class and the cache class down to half the budget, keeping what the
    /// last draw used. [`Critical`](MemoryPressureLevel::Critical) releases
    /// both classes whole, resets the glyph atlas, and drops the fragment
    /// programs and the scratch the pools keep; its built-in pipelines stay.
    /// The retained class is the windows', which their slots release.
    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        // What this drops retires after the newest submission, which may
        // read it.
        self.sweep_memory();
        self.return_frame_textures();
        if level == MemoryPressureLevel::Moderate {
            self.with_holders(|ledger, holders| {
                let _ = evict_class(ledger, holders, MemoryClass::Transient);
                let half = ledger.budget() / 2;
                let _ = evict_under_pressure(ledger, holders, half);
            });
        } else {
            self.with_holders(|ledger, holders| {
                let _ = evict_class(ledger, holders, MemoryClass::Transient);
                let _ = evict_class(ledger, holders, MemoryClass::Cache);
            });
            self.glyph_atlas.reset();
            self.resources.texture_cache_mut().release_refusals();
            self.segment_pool.clear();
            self.ramps.release();
            self.pipelines.reclaim_fragment_programs();
            self.state.clear_clip_pool();
            self.batcher.reclaim_scratch();
            self.replay_resources.release_scene3d_scratch();
            self.overlay_marks.shrink();
        }
        self.follow_eviction();
        self.fit_glyph_pages();
    }

    /// Releases the transient class, which the next frame refills, keeping
    /// the caches warm: called when no slot is shown and when the executor
    /// stands idle.
    pub(crate) fn release_transient(&mut self) {
        self.sweep_memory();
        self.return_frame_textures();
        self.with_holders(|ledger, holders| {
            let _ = evict_class(ledger, holders, MemoryClass::Transient);
        });
        self.state.clear_clip_pool();
        self.batcher.reclaim_scratch();
        self.segment_pool.clear();
        self.overlay_marks.shrink();
        self.follow_eviction();
        self.fit_glyph_pages();
    }

    /// Releases the retired charges whose submissions the device completed,
    /// and notes the last submission for the objects dropped from now on:
    /// called at each draw's start, after each poll of the device, and before
    /// a report reads the ledger.
    pub(crate) fn sweep_memory(&mut self) {
        let completed = self.domain.completed_submission();
        let submitted = self.domain.last_submission();
        self.resources.memory.sweep(completed, submitted);
    }

    /// The engine's memory as a report carries it, read from every holder.
    pub(crate) fn memory_snapshot(&mut self) -> EngineMemory {
        self.sweep_memory();
        self.with_holders(|ledger, holders| ledger.measure(holders))
    }

    /// Read-only access to the sample attachment cache for tests.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sample_attachments(
        &self,
    ) -> &crate::resources::sample_attachments::SampleAttachments {
        self.resources.sample_attachments()
    }

    /// The ledger that outlives this painter, torn down after a panic: the
    /// holders are read once more, so what they made after the last read
    /// retires with the rest (`MemoryLedger::survivor`).
    pub(crate) fn take_surviving_ledger(&mut self) -> crate::resources::memory::MemoryLedger {
        let _held = self.memory_snapshot();
        std::mem::take(&mut self.resources.memory).survivor()
    }

    /// Returns the filter transients and the clip masks of a frame that did
    /// not end to the layer pool, so its idle textures can go, and drops the
    /// replay's bindings and scratch, which the next frame builds again.
    fn return_frame_textures(&mut self) {
        self.replay_resources
            .reclaim(self.resources.layer_texture_pool_mut());
        let replay = &mut self.replay;
        replay.reclaim(self.resources.layer_texture_pool_mut());
    }

    /// What follows an eviction: a bind group over an evicted image goes now
    /// rather than at the next image draw, so it keeps no freed texture
    /// alive. A kept recording over an evicted image or tile of glyphs stays
    /// in the recording cache: its splice finds the generation it holds gone
    /// and records again (ADR-0461 §3, ADR-0511 §4).
    fn follow_eviction(&mut self) {
        let cache = self.resources.texture_cache_mut();
        if cache.take_placements_gone() {
            self.replay
                .retain_placed_image_bindings(self.resources.texture_cache());
        }
    }

    /// Gives a glyph page made smaller its smaller texture now, since no
    /// frame may follow, and lets go of the bindings over the larger one.
    ///
    /// Between frames only: where the copies are refused or fault, the atlas
    /// is emptied, and a frame being recorded names its texels. In a frame
    /// the pages follow before its passes are encoded.
    fn fit_glyph_pages(&mut self) {
        if self.glyph_atlas.is_resized() {
            let domain = Arc::clone(&self.domain);
            let faults = domain.frame_errors().divert();
            let sent = self.send_glyphs();
            // The atlas is empty after either, which is what was asked for
            // and more.
            if let Some(fault) = faults.close() {
                self.glyph_atlas.reset();
                tracing::warn!(?fault, "the glyph pages were dropped instead of shrunk");
            } else if let Err(refused) = sent {
                tracing::warn!(%refused, "the glyph pages were dropped instead of shrunk");
            }
        }
        self.replay
            .gradient_stops
            .release_glyph_pages_but(self.glyph_atlas.bindings());
    }
}

/// Notes the bytes the draw still holds past the budget once the order has
/// evicted all it could.
fn note_overrun(ledger: &mut MemoryLedger, holders: &mut [&mut dyn MemoryHolder]) {
    let held = ledger.read(holders);
    ledger.note_overrun(held);
}
