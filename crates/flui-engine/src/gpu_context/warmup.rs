//! Pipeline cache persistence, background worker warm-up ordering, and shared
//! [`FramePainter`] checkout and panic recovery (`ADR-0456 §6`, `ADR-0305 §7`).

use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_painting::paint::FragmentProgram;

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::store::PipelineStore;
#[cfg(not(target_arch = "wasm32"))]
use crate::replay::{
    pipeline_set::PipelineSet,
    pipeline_warmup::{Warmed, WarmupStart},
};
use crate::{
    blit::SurfaceBlitter,
    device::{domain::DeviceDomain, pipeline_device::PipelineSource},
    error::Result,
    executor::SlotId,
    gpu_context::{GpuContext, slots::ContextSlot},
    painter::FramePainter,
    pipelines::{WarmupScope, registered::ProgramDraws},
    replay::pipeline_library::PipelineLibrary,
};

impl GpuContext {
    /// Create the driver's pipeline cache from the data `storage` kept for
    /// this adapter, and save the cache's data there as the pipeline worker
    /// builds (ADR-0456 §6), off the frame path. A driver without a disk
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

    /// What the context's pipelines are created from: its driver's pipeline
    /// cache, where the device has one, and the device's shader modules.
    pub(super) fn pipeline_source(&self) -> PipelineSource {
        #[cfg(not(target_arch = "wasm32"))]
        let cache = self.pipeline_store.as_ref().map(PipelineStore::cache);
        // WebGPU has no pipeline cache.
        #[cfg(target_arch = "wasm32")]
        let cache = None;
        PipelineSource::new(cache, self.domain.shader_modules())
    }

    /// Orders from the context's worker what it lacks of `format`'s
    /// pipelines, to `scope` (ADR-0456 §6). wasm32 builds between frames
    /// instead ([`GpuContext::step_warmup`]).
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            clippy::unused_self,
            clippy::needless_pass_by_ref_mut,
            reason = "wasm32 has no thread to warm pipelines on; `step_warmup` builds them"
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
                let can_mipmap_wide = self.can_mipmap_wide;
                self.warmup = (!refused)
                    .then(|| {
                        crate::replay::pipeline_warmup::PipelineWarmup::start(
                            Arc::clone(&self.domain),
                            self.pipeline_store.clone(),
                            can_mipmap_wide,
                        )
                    })
                    .flatten();
            }
            let mipmaps = self.library_mut().map(|held| held.mipmaps().clone());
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
                WarmupStart::Held(Box::new(held), mipmaps)
            } else if has_library || warmup.owes_library() {
                WarmupStart::Set(mipmaps)
            } else {
                WarmupStart::Library
            };
            let scope = if reached {
                WarmupScope::FirstFrame
            } else {
                scope
            };
            warmup.set_programs(&self.programs);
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
            let has_overlays = !entry.debug_overlays().is_empty();
            self.warm_pipelines(format, WarmupScope::FirstFrame);
            if has_overlays {
                self.warm_overlay_pipeline(format);
            }
            return;
        }
        let Some((formats, has_overlays)) = self.window_slot(slot).and_then(|(window, gpu)| {
            window
                .expected_formats(&gpu)
                .map(|formats| (formats, !window.debug_overlays().is_empty()))
        }) else {
            return;
        };
        self.warm_pipelines(formats.working, WarmupScope::EveryKey);
        if self.blit.is_none() {
            let source = self.pipeline_source();
            self.blit = Some(SurfaceBlitter::with_domain(
                Arc::clone(&self.domain),
                source,
            ));
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.warm_format(formats.presented);
            if has_overlays {
                blit.warm_overlay_format(formats.presented);
            }
        }
    }

    pub(super) fn warm_overlay_pipeline(&mut self, format: wgpu::TextureFormat) {
        if self.rebuilding || self.domain.is_lost() {
            return;
        }
        if self.blit.is_none() {
            let source = self.pipeline_source();
            self.blit = Some(SurfaceBlitter::with_domain(
                Arc::clone(&self.domain),
                source,
            ));
        }
        if let Some(blit) = self.blit.as_mut() {
            blit.warm_overlay_format(format);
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
            let Some(warmed) = warmed else {
                return;
            };
            self.take_warmed(warmed);
        }
    }

    #[cfg(target_arch = "wasm32")]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "wasm32 has no thread to warm pipelines on; the frame builds them"
    )]
    fn adopt_warmed(&mut self, _format: wgpu::TextureFormat) {}

    /// Waits for every library and set the worker owes and takes them, so
    /// the sets a registration builds into are every set an earlier order
    /// asked for: an answer to an order sent before the registration
    /// carries the list of that order (ADR-0456 §1). A panic of the worker
    /// is logged and discarded: the frames build what it had not reached.
    #[cfg(not(target_arch = "wasm32"))]
    fn take_owed(&mut self) {
        let mut caught = FirstPanic::new();
        caught.contain(|| {
            while let Some(warmup) = self.warmup.as_mut()
                && warmup.owes_a_first_set()
                && let Some(warmed) = warmup.wait()
            {
                self.take_warmed(warmed);
            }
        });
        if let Some(payload) = caught.into_payload() {
            crate::pipelines::discard_logged(
                payload,
                "the pipeline warm-up panicked; frames build the pipelines it had not reached",
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take_warmed(&mut self, warmed: Warmed) {
        let programs = self.programs.clone();
        match warmed {
            Warmed::Library(mut library) => {
                library.adopt_programs(&programs);
                if let Some(painter) = self.painter.as_mut() {
                    painter.adopt_library(library);
                } else if let Some(held) = self.pipelines.as_mut() {
                    held.adopt_library(library);
                } else {
                    self.pipelines = Some(library);
                }
            }
            Warmed::Set(format, mut set) => {
                set.adopt_programs(&programs);
                match self.library_mut() {
                    Some(held) => held.adopt(format, *set),
                    None => drop(set),
                }
            }
            #[cfg(test)]
            Warmed::Settled(_) => {}
        }
    }

    fn library_mut(&mut self) -> Option<&mut PipelineLibrary> {
        match self.painter.as_mut() {
            Some(painter) => Some(painter.pipelines_mut()),
            None => self.pipelines.as_mut(),
        }
    }

    #[cfg(feature = "testing")]
    pub(crate) fn seed_unwarmed_library(&mut self, format: wgpu::TextureFormat) {
        let library =
            PipelineLibrary::on_frame(self.domain.device(), &self.pipeline_source(), format);
        let _ = library.take_pipeline_builds();
        self.pipelines = Some(library);
    }

    #[cfg(feature = "testing")]
    pub(crate) fn select_library_format(&mut self, format: wgpu::TextureFormat) {
        let domain = Arc::clone(&self.domain);
        if let Some(library) = self.library_mut() {
            library.select(domain.device(), format);
            let _ = library.take_pipeline_builds();
        }
    }

    #[cfg(feature = "testing")]
    pub(crate) fn take_library_pipeline_builds(&mut self) -> u32 {
        self.library_mut()
            .as_deref()
            .map_or(0, PipelineLibrary::take_pipeline_builds)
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
    /// ordering and adopting warmed pipelines first (ADR-0456 §5, §6).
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
                    &self.pipeline_source(),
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
        // A set the frame or the worker built before a registration takes
        // the list here; what it lacks of it, the draw builds.
        painter.pipelines_mut().adopt_programs(&self.programs);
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

    /// Registers `draws`' program, whose pipelines this context builds ahead
    /// of the frames that draw it, in every format it draws to, and keeps
    /// through a memory trim and a device rebuild until
    /// [`Self::unregister_fragment_program`] (ADR-0456 §1). Draws of a
    /// program registered before take its place, and the pipelines only
    /// the earlier draws asked for go.
    ///
    /// The sets this context holds build the pipelines now, after the sets
    /// the pipeline worker still owes them arrive; a panic of the worker
    /// found while waiting is logged and discarded, and the frames build
    /// what it had not reached. Every set made later (a new format's, a
    /// rebuilt device's) carries them when the worker hands it over, or
    /// keeps each with the registration from the frame that first draws it
    /// where no worker serves the context.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` rejects the program, or the device binds no fragment
    /// program, and
    /// [`Error::RegisteredProgramLimit`](crate::error::Error::RegisteredProgramLimit)
    /// when the context keeps [`crate::MAX_REGISTERED_PROGRAMS`] other
    /// programs; nothing is registered then.
    pub fn register_fragment_program(&mut self, draws: ProgramDraws) -> Result<()> {
        let program = draws.program();
        crate::pipelines::fragment_program::validate_program(program)?;
        if !crate::replay::pipeline_set::draws_fragment_programs(self.domain.device()) {
            return Err(crate::error::Error::InvalidFragmentShader {
                label: program.label().to_owned(),
                reason: "the device binds no fragment program".to_owned(),
            });
        }
        self.programs = self.programs.with(draws)?;
        if self.rebuilding || self.domain.is_lost() {
            return Ok(());
        }
        // The sets an order sent before this registration answers with carry
        // that order's list: they are taken first, so the build below
        // reaches them (ADR-0456 §1).
        #[cfg(not(target_arch = "wasm32"))]
        self.take_owed();
        self.hand_programs_on();
        let domain = Arc::clone(&self.domain);
        match self.library_mut() {
            Some(library) => library.build_programs(domain.device()),
            None => Ok(()),
        }
    }

    /// Lets go of `program`'s registration and the pipelines it kept;
    /// nothing when it is not registered. A frame that draws it again builds
    /// what it draws with. It waits for nothing: a set the worker hands
    /// over later takes the list as the context adopts it.
    pub fn unregister_fragment_program(&mut self, program: &FragmentProgram) {
        self.programs = self.programs.without(program.id());
        if self.rebuilding || self.domain.is_lost() {
            return;
        }
        self.hand_programs_on();
    }

    /// Gives the registered list to the worker's next orders and to every
    /// set this context holds, building nothing.
    fn hand_programs_on(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(warmup) = self.warmup.as_mut() {
            warmup.set_programs(&self.programs);
        }
        let programs = self.programs.clone();
        if let Some(library) = self.library_mut() {
            library.adopt_programs(&programs);
        }
    }

    /// Builds, for about `budget`, what the sets this context holds left to
    /// first use, where no worker builds it: on wasm32, which has no thread,
    /// and on a context whose worker the OS refused or that ended
    /// (ADR-0456 §4). A call builds at least one pipeline when any is left,
    /// and answers whether it stopped before the end of the lists; a context
    /// a worker serves builds nothing here and answers `false`.
    ///
    /// On wasm32 the executor's turn that drew calls it with a 2 ms budget.
    pub fn step_warmup(&mut self, budget: web_time::Duration) -> bool {
        if self.rebuilding || self.domain.is_lost() {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self
                .warmup
                .as_ref()
                .is_some_and(crate::replay::pipeline_warmup::PipelineWarmup::serves)
            {
                return false;
            }
            while let Some(warmed) = self
                .warmup
                .as_mut()
                .and_then(crate::replay::pipeline_warmup::PipelineWarmup::poll)
            {
                self.take_warmed(warmed);
            }
        }
        let can_mipmap_wide = self.can_mipmap_wide;
        let already_complete = match self.library_mut() {
            Some(library) => {
                if library.is_deferred_complete(can_mipmap_wide) {
                    #[cfg(not(target_arch = "wasm32"))]
                    let needs_save = library.take_unsaved_builds();
                    #[cfg(target_arch = "wasm32")]
                    let needs_save = false;
                    Some(needs_save)
                } else {
                    None
                }
            }
            None => return false,
        };
        if let Some(needs_save) = already_complete {
            #[cfg(not(target_arch = "wasm32"))]
            if needs_save {
                PipelineStore::save_contained(&self.domain, self.pipeline_store.as_ref());
            }
            #[cfg(target_arch = "wasm32")]
            let _ = needs_save;
            return false;
        }
        let started = web_time::Instant::now();
        let domain = Arc::clone(&self.domain);
        let device = domain.device();
        let mut built = false;
        if let Some(library) = self.library_mut() {
            while library.mipmaps().warm_next(device, can_mipmap_wide) {
                built = true;
                #[cfg(not(target_arch = "wasm32"))]
                library.mark_unsaved_builds();
                if started.elapsed() >= budget {
                    return true;
                }
            }
            for set in library.sets_mut() {
                if set.is_deferred_complete() {
                    continue;
                }
                for which in set.deferred(device) {
                    if built && started.elapsed() >= budget {
                        return true;
                    }
                    if set.build_deferred(device, which) > 0 {
                        built = true;
                    }
                }
                set.mark_deferred_complete();
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                if built {
                    library.mark_unsaved_builds();
                }
                if library.take_unsaved_builds() {
                    PipelineStore::save_contained(&domain, self.pipeline_store.as_ref());
                }
            }
        }
        false
    }
}

/// The slice of a frame the web's executor gives [`GpuContext::step_warmup`]
/// after each turn that drew (ADR-0456 §4): an eighth of a 60 Hz frame.
#[cfg(target_arch = "wasm32")]
pub(super) const STEP_AFTER_A_FRAME: web_time::Duration = web_time::Duration::from_millis(2);
