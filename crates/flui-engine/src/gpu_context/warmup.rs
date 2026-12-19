//! Pipeline cache persistence, background worker warm-up ordering, and shared
//! [`FramePainter`] checkout and panic recovery (`ADR-0420 §2`, `ADR-0305 §7`).

use std::sync::Arc;

use flui_foundation::panic::FirstPanic;

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::{
    set::PipelineSet,
    store::PipelineStore,
    warmup::{Warmed, WarmupStart},
};
use crate::{
    blit::SurfaceBlitter,
    device::domain::DeviceDomain,
    error::Result,
    executor::SlotId,
    gpu_context::{GpuContext, slots::ContextSlot},
    painter::FramePainter,
    pipelines::{WarmupScope, library::PipelineLibrary},
};

impl GpuContext {
    /// Create the driver's pipeline cache from the data `storage` kept for
    /// this adapter, and save the cache's data there as the pipeline worker
    /// builds (ADR-0420 §2), off the frame path. A driver without a disk
    /// cache of its own (Android's Vulkan drivers) then compiles a pipeline
    /// once, not at every launch.
    ///
    /// Call it once, after [`Self::bootstrap`] and before the first slot
    /// attaches: a pipeline built before it is not in the cache. It does
    /// nothing where the device has no pipeline cache (every backend but
    /// Vulkan). It never fails: a value that cannot be read starts the cache
    /// cold, and one that is not this adapter's cache is emptied as well, so
    /// it is not read again.
    ///
    /// # Safety
    ///
    /// Nothing but this engine writes [`PIPELINE_CACHE`](crate::PIPELINE_CACHE)
    /// in `storage`. The driver trusts the cache data it is handed, and the
    /// stored envelope's digest proves the data unaltered by accident, not
    /// unforged: a value another writer put there with a matching digest
    /// reaches the driver as it is. Where `storage` is files in the
    /// application's own data directory, a host keeps the name from the storage
    /// it hands other code; a program that writes those files directly is
    /// trusted as with any file the application reads back.
    #[cfg(not(target_arch = "wasm32"))]
    #[expect(
        unsafe_code,
        reason = "the driver trusts the stored cache data, which only the storage's writers can keep honest"
    )]
    pub async unsafe fn load_pipeline_cache(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let adapter = self.adapter.get_info();
        // SAFETY: this function's contract is `PipelineStore::load`'s: only
        // the engine's `save` writes the name, so an envelope for this
        // adapter carries the bytes a cache's `get_data` returned for it.
        self.pipeline_store =
            unsafe { PipelineStore::load(self.domain.device(), &adapter, storage) }.await;
    }

    /// A cold pipeline cache saved to `storage`, for a context whose stored
    /// data could not be read in time: this run compiles every pipeline, and
    /// its warm-up still saves them for the next. Nothing where the device has
    /// no pipeline cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pipeline_cache_cold(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let adapter = self.adapter.get_info();
        self.pipeline_store = PipelineStore::cold(self.domain.device(), &adapter, storage);
    }

    /// The pipeline cache the device's pipelines are created through.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn driver_cache(&self) -> Option<&wgpu::PipelineCache> {
        self.pipeline_store.as_ref().map(PipelineStore::cache)
    }

    /// WebGPU has no pipeline cache.
    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        reason = "WebGPU has no pipeline cache; native targets read the context's"
    )]
    pub(super) fn driver_cache(&self) -> Option<&wgpu::PipelineCache> {
        None
    }

    /// Orders from the context's worker what it lacks of `format`'s
    /// pipelines, to `scope` (ADR-0420 §2). wasm32 builds on the frame.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 has no thread to warm pipelines on; the frame builds them"
        )
    )]
    pub(crate) fn warm_pipelines(&mut self, format: wgpu::TextureFormat, scope: WarmupScope) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.rebuilding || self.domain.is_lost() {
                return;
            }
            let has_library = self.painter.is_some() || self.pipelines.is_some();
            let has_format = self.library_mut().is_some_and(|held| held.has(format));
            let (coming, reached) = self.warmup.as_ref().map_or((false, false), |warmup| {
                let coming = warmup.owes(format) && (has_library || warmup.owes_library());
                (coming, warmup.covers(format, scope))
            });
            let lacks = !has_format && !coming;
            let widens = !reached && (scope == WarmupScope::EveryKey || !has_format);
            if !lacks && !widens {
                return;
            }
            if self.warmup.is_none() {
                #[cfg(test)]
                let refused = self.faults.worker_thread_refused;
                #[cfg(not(test))]
                let refused = false;
                self.warmup = (!refused)
                    .then(|| {
                        crate::pipelines::warmup::PipelineWarmup::start(
                            Arc::clone(&self.domain),
                            self.pipeline_store.clone(),
                        )
                    })
                    .flatten();
            }
            let held = self
                .library_mut()
                .and_then(|held| held.set(format).map(PipelineSet::to_grow));
            let Some(warmup) = self.warmup.as_mut() else {
                return;
            };
            #[cfg(test)]
            if self.faults.take_warmup_panic() {
                warmup.panic_in_next_order();
            }
            let start = if let Some(held) = held {
                WarmupStart::Held(Box::new(held))
            } else if has_library || warmup.owes_library() {
                WarmupStart::Set
            } else {
                WarmupStart::Library
            };
            let scope = if reached {
                WarmupScope::FirstFrame
            } else {
                scope
            };
            let ordered = warmup.order(format, scope, start);
            #[cfg(test)]
            if ordered && !has_format {
                self.faults.builds.pipeline_sets += 1;
            }
            #[cfg(not(test))]
            let _ = ordered;
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (format, scope);
    }

    /// Orders the pipelines the frames of `slot` draw with, containing and
    /// logging any panic so a slot's attach, restore, or configure outcome is
    /// never unwound by optional background warm-up.
    pub(super) fn warm_slot(&mut self, slot: SlotId) {
        let mut caught = FirstPanic::new();
        caught.contain(|| self.order_slot(slot));
        if let Some(payload) = caught.into_payload() {
            crate::pipelines::discard_logged(
                payload,
                "warming a slot's pipelines panicked; its frames build what was not reached",
            );
        }
    }

    fn order_slot(&mut self, slot: SlotId) {
        if self.rebuilding || self.domain.is_lost() {
            return;
        }
        #[cfg(test)]
        assert!(
            !self.faults.take_slot_warmup_panic(),
            "injected panic warming a slot's pipelines"
        );
        if let Some(ContextSlot::Offscreen(entry)) =
            self.slots.get(slot).map(|record| &record.target)
        {
            let format = entry.format;
            self.warm_pipelines(format, WarmupScope::FirstFrame);
            return;
        }
        let Some(formats) = self
            .window_slot(slot)
            .and_then(|(window, gpu)| window.expected_formats(&gpu))
        else {
            return;
        };
        self.warm_pipelines(formats.working, WarmupScope::EveryKey);
        if self.blit.is_none() {
            let cache = self.driver_cache().cloned();
            self.blit = Some(SurfaceBlitter::with_domain(Arc::clone(&self.domain), cache));
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.warm_format(formats.presented);
        }
    }

    /// Takes what the worker has built since the last frame without waiting,
    /// waiting only while the worker owes what this frame cannot draw without.
    #[cfg(not(target_arch = "wasm32"))]
    fn adopt_warmed(&mut self, format: wgpu::TextureFormat) {
        loop {
            let has_library = self.painter.is_some() || self.pipelines.is_some();
            let has_format = self.library_mut().is_some_and(|held| held.has(format));
            let Some(warmup) = self.warmup.as_mut() else {
                return;
            };
            let needed =
                (!has_library && warmup.owes_library()) || (!has_format && warmup.owes(format));
            let warmed = if needed { warmup.wait() } else { warmup.poll() };
            match warmed {
                Some(Warmed::Library(library)) => match self.library_mut() {
                    Some(held) => held.adopt_library(library),
                    None => self.pipelines = Some(library),
                },
                Some(Warmed::Set(format, set)) => match self.library_mut() {
                    Some(held) => held.adopt(format, *set),
                    None => drop(set),
                },
                #[cfg(test)]
                Some(Warmed::Settled(_)) => {}
                None => return,
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "wasm32 has no thread to warm pipelines on; the frame builds them"
    )]
    fn adopt_warmed(&mut self, _format: wgpu::TextureFormat) {}

    #[cfg(not(target_arch = "wasm32"))]
    fn library_mut(&mut self) -> Option<&mut PipelineLibrary> {
        match self.painter.as_mut() {
            Some(painter) => Some(painter.pipelines_mut()),
            None => self.pipelines.as_mut(),
        }
    }

    #[inline(never)]
    fn build_painter(
        domain: Arc<DeviceDomain>,
        pipelines: &mut Option<PipelineLibrary>,
        size: (u32, u32),
    ) -> Box<FramePainter> {
        Box::new(FramePainter::with_pipelines(domain, pipelines, size))
    }

    /// Check out the shared painter retargeted to `format` and `size`,
    /// ordering and adopting warmed pipelines first (ADR-0420 §1, §2).
    pub(super) fn take_painter(
        &mut self,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        scope: WarmupScope,
    ) -> Box<FramePainter> {
        self.warm_pipelines(format, scope);
        self.adopt_warmed(format);
        if self.painter.is_none() {
            #[cfg(test)]
            {
                self.faults.builds.glyph_atlases += 1;
            }
            if self.pipelines.is_none() {
                #[cfg(test)]
                {
                    self.faults.builds.pipeline_sets += 1;
                }
                self.pipelines = Some(PipelineLibrary::on_frame(
                    self.domain.device(),
                    self.driver_cache(),
                    format,
                ));
            }
            let mut painter =
                Self::build_painter(Arc::clone(&self.domain), &mut self.pipelines, size);
            // A painter after a panicked one takes over the ledger that still
            // counts the windows' retained images.
            if let Some(kept) = self.kept_memory.take() {
                *painter.memory_mut() = kept;
            }
            painter.memory_mut().set_explicit_budget(self.memory_budget);
            self.painter = Some(painter);
            #[cfg(test)]
            if self.faults.take_setup_refusal() {
                super::faults::refused_allocation(self.domain.device());
            }
        }
        let painter = self
            .painter
            .as_mut()
            .expect("BUG: the painter was put in place above");
        #[cfg(test)]
        assert!(
            !self.faults.take_setup_panic(),
            "injected panic in a frame's painter setup"
        );
        #[cfg(test)]
        let sets_before = painter.pipeline_sets_built();
        painter.set_pass_profiling(self.pass_profiling);
        painter.retarget(format);
        // A window frame sets its window's headroom; any other frame has none.
        painter.sample_images_for(1.0);
        #[cfg(test)]
        {
            self.faults.builds.pipeline_sets += painter.pipeline_sets_built() - sets_before;
        }
        self.painter
            .take()
            .expect("BUG: the painter was put in place above")
    }

    /// Drop `painter`, whose frame unwound, and keep its pipelines for the
    /// next painter under `caught` (ADR-0305 §7).
    pub(super) fn keep_pipelines(
        &mut self,
        mut painter: Box<FramePainter>,
        caught: &mut FirstPanic,
    ) {
        self.painter_reports.gather(&mut painter);
        // The painter's holders go with it, and what they charged; the
        // windows' retained images stay, counted by the ledger kept here.
        self.kept_memory = Some(painter.take_surviving_ledger());
        #[cfg(test)]
        let cleanup_panics = self.faults.take_cleanup_panic();
        self.pipelines = caught.contain(|| {
            let pipelines = painter.into_pipelines();
            #[cfg(test)]
            assert!(!cleanup_panics, "injected panic dropping a torn painter");
            pipelines
        });
    }

    /// Validate and pre-compile `program` into this context's AOT pipeline
    /// library ahead of frame execution.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` validation rejects `program`.
    pub fn precompile_fragment_program(
        &mut self,
        program: &flui_painting::paint::FragmentProgram,
    ) -> Result<()> {
        if self.painter.is_none() {
            let painter = self.take_painter(
                wgpu::TextureFormat::Rgba8Unorm,
                (1, 1),
                WarmupScope::FirstFrame,
            );
            self.painter = Some(painter);
        }
        let Some(painter) = self.painter.as_mut() else {
            unreachable!("BUG: painter installed immediately above");
        };
        painter.precompile_fragment_program(program)
    }
}
