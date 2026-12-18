//! The painter's side of the memory ledger (ADR-0461): the draw tick its
//! holders stamp, the one pass at a frame's end, the budget held at each
//! chunk boundary, and the pressure levels mapped onto the ledger's order.
//!
//! The holders are the painter's resources ([`GpuResources::memory_holders`])
//! and its own caches: the glyph atlas, the recording cache, the path cache
//! and the early-Z attachments. One order evicts across all of them:
//! transient before cache, the entry the oldest draw used first, never one
//! the current draw used ([`evict_to`]).
//!
//! [`GpuResources::memory_holders`]: crate::resources::GpuResources::memory_holders

use flui_foundation::EngineMemory;
use flui_foundation::memory::MemoryPressureLevel;

use super::FramePainter;
use crate::resources::memory::{
    Evicted, MemoryClass, MemoryHolder, MemoryLedger, evict_aged, evict_class, evict_to,
};

impl FramePainter {
    /// Runs `pass` over the ledger and every holder of the painter.
    fn with_holders<R>(
        &mut self,
        pass: impl FnOnce(&mut MemoryLedger, &mut [&mut dyn MemoryHolder]) -> R,
    ) -> R {
        let (ledger, [layers, buffers, uniforms, images, luts, scenes]) =
            self.resources.memory_holders();
        let mut holders: [&mut dyn MemoryHolder; 10] = [
            layers,
            buffers,
            uniforms,
            images,
            luts,
            scenes,
            &mut self.glyph_atlas,
            &mut self.recording_cache,
            &mut self.batcher.path_cache,
            &mut self.replay.early_z,
        ];
        pass(ledger, &mut holders)
    }

    /// Begins a draw: the ledger's tick advances and every holder stamps the
    /// entries it uses from now on with it. A frame drawn alone begins one;
    /// the executor begins one per turn that draws, for all its windows.
    pub(crate) fn begin_draw(&mut self) {
        self.sweep_memory();
        self.with_holders(|ledger, holders| {
            ledger.advance_tick();
            let now = ledger.tick();
            for holder in holders.iter_mut() {
                holder.begin_draw(now);
            }
        });
    }

    /// The frame's one memory pass, after its last submit: the charges follow
    /// what each holder keeps, the entries past their age go, then the
    /// budget holds.
    pub(crate) fn memory_pass(&mut self) {
        // Close the glyph atlas's frame: the slots this frame drew become
        // evictable at a page's limit (ADR-0480). Once per frame and not per
        // `render` pass: advancing mid-frame would let an earlier
        // backdrop-filter pass's glyphs be evicted under a later pass.
        self.glyph_atlas.end_frame();
        self.sweep_memory();
        let repacked = self.resources.texture_cache_mut().repack_atlas();
        let evicted = self.with_holders(|ledger, holders| {
            for holder in holders.iter_mut() {
                holder.settle(ledger);
            }
            let mut evicted = evict_aged(ledger, holders);
            let budget = ledger.budget();
            evicted += evict_to(ledger, holders, budget);
            evicted
        });
        self.follow_eviction(Evicted {
            bytes: evicted.bytes,
            invalidates: evicted.invalidates || repacked,
        });
    }

    /// Holds the budget at a chunk boundary of the frame being recorded.
    ///
    /// The path cache is the holder a frame's recording grows without bound:
    /// its entries are copied into the frame's batches when drawn, so even
    /// the ones this draw used can go, least recently used first, once the
    /// entries of earlier draws are gone. The other holders hold until the
    /// frame's memory pass.
    pub(crate) fn hold_budget(&mut self) {
        let ledger = &mut self.resources.memory;
        let paths = &mut self.batcher.path_cache;
        paths.settle(ledger);
        let budget = ledger.budget();
        if ledger.budgeted() > budget {
            let _ = evict_to(ledger, &mut [&mut *paths], budget);
            let over = ledger.budgeted().saturating_sub(budget);
            if over > 0 {
                let after = ledger.tick().next();
                let _ = paths.evict_oldest(ledger, MemoryClass::Cache, after, over);
            }
        }
    }

    /// Notes what a chunk boundary left of the budget, the path cache's
    /// growth since the last settle included, for a test to read.
    #[cfg(test)]
    pub(crate) fn note_chunk_boundary(&mut self) {
        self.batcher.path_cache.settle(&mut self.resources.memory);
        self.resources.memory.note_held();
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
        self.return_frame_textures();
        let evicted = if level == MemoryPressureLevel::Moderate {
            self.with_holders(|ledger, holders| {
                let mut evicted = evict_class(ledger, holders, MemoryClass::Transient);
                let half = ledger.budget() / 2;
                evicted += evict_to(ledger, holders, half);
                evicted
            })
        } else {
            let evicted = self.with_holders(|ledger, holders| {
                let mut evicted = evict_class(ledger, holders, MemoryClass::Transient);
                evicted += evict_class(ledger, holders, MemoryClass::Cache);
                evicted
            });
            self.glyph_atlas.reset();
            self.glyph_atlas.settle(&mut self.resources.memory);
            self.segment_pool.clear();
            self.pipelines.reclaim_fragment_programs();
            self.state.clear_clip_pool();
            self.batcher.reclaim_scratch();
            self.resources.release_scene3d_scratch();
            evicted
        };
        self.follow_eviction(evicted);
    }

    /// Releases the transient class, which the next frame refills, keeping
    /// the caches warm: called when no slot is shown and when the executor
    /// stands idle.
    pub(crate) fn release_transient(&mut self) {
        self.return_frame_textures();
        let evicted = self
            .with_holders(|ledger, holders| evict_class(ledger, holders, MemoryClass::Transient));
        self.state.clear_clip_pool();
        self.batcher.reclaim_scratch();
        self.segment_pool.clear();
        self.follow_eviction(evicted);
    }

    /// Releases the retired charges whose submissions the device completed:
    /// called at each draw's start, after each poll of the device, and before
    /// a report reads the ledger.
    pub(crate) fn sweep_memory(&mut self) {
        let completed = self.domain.completed_submission();
        self.resources.memory.sweep(completed);
    }

    /// The ledger as a report carries it, its charges settled first.
    pub(crate) fn memory_snapshot(&mut self) -> EngineMemory {
        self.sweep_memory();
        self.with_holders(|ledger, holders| {
            for holder in holders.iter_mut() {
                holder.settle(ledger);
            }
            ledger.snapshot()
        })
    }

    /// Returns the filter transients and the clip masks the replay holds to
    /// the layer pool, so its idle textures can go.
    fn return_frame_textures(&mut self) {
        self.resources.release_frame_graph();
        let replay = &mut self.replay;
        replay.reclaim(
            MemoryPressureLevel::Critical,
            self.resources.layer_texture_pool_mut(),
        );
    }

    /// What follows an eviction: a kept recording that names an evicted
    /// image or glyph is recorded again, and a bind group over an evicted
    /// texture goes now rather than at the next image draw.
    fn follow_eviction(&mut self, evicted: Evicted) {
        if evicted.invalidates {
            self.recording_cache.advance_epoch();
        }
        self.replay
            .sync_texture_bind_group_epoch(self.resources.texture_cache().bind_group_epoch());
        self.sync_resource_epoch();
    }
}
