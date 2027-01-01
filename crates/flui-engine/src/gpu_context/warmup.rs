//! What a context orders from its pipeline warm-up, and when; what it keeps
//! of its pipelines between runs; and the checkout of the shared
//! [`FramePainter`] (ADR-0456 §6, ADR-0513 §4, ADR-0305 §7).

use std::sync::Arc;

use flui_foundation::panic::FirstPanic;
use flui_painting::paint::FragmentProgram;
use smallvec::SmallVec;

#[cfg(not(target_arch = "wasm32"))]
use crate::pipelines::store::PipelineStore;
use crate::{
    device::pipeline_device::PipelineSource,
    error::Result,
    executor::SlotId,
    gpu_context::{
        GpuContext,
        pipeline_warmup::{Order, PipelineWarmup},
        slots::ContextSlot,
    },
    painter::FramePainter,
    pipelines::registered::ProgramDraws,
    surface::slot::SlotFormats,
};

impl GpuContext {
    /// Takes up what an earlier run kept of its pipelines in `storage`, and
    /// has the warm-up save there what this one adds (ADR-0513 §4), off the
    /// frame path: the driver's pipeline cache on Vulkan, whose drivers do not
    /// all have one on disk (Android's), and the bytecode of the shaders on
    /// Direct3D 12 (ADR-0519). A shader is then compiled once, not at every
    /// launch.
    ///
    /// Call it once, after [`Self::bootstrap`] and before the first slot
    /// attaches: a pipeline built before it is not saved. It does nothing on
    /// another backend, which has nothing to keep. It never fails: with a value
    /// that cannot be read the run starts cold, and one that is another
    /// adapter's or another compiler's is emptied as well, so it is not read
    /// again.
    ///
    /// # Safety
    ///
    /// Nothing but this engine writes [`PIPELINE_CACHE`](crate::PIPELINE_CACHE)
    /// in `storage`. The driver trusts the cache data or the bytecode it is handed, and the
    /// stored envelope's digest proves the data unaltered by accident, not
    /// unforged: a value another writer put there with a matching digest
    /// reaches the driver as it is. Where `storage` is files in the
    /// application's own data directory, a host keeps the name from the storage
    /// it hands other code; a program that writes those files directly is
    /// trusted as with any file the application reads back.
    #[cfg(not(target_arch = "wasm32"))]
    #[expect(
        unsafe_code,
        reason = "the driver trusts the stored data, which only the storage's writers can keep honest"
    )]
    pub async unsafe fn load_pipeline_cache(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let adapter = self.adapter.get_info();
        let domain = Arc::clone(&self.domain);
        // SAFETY: this function's contract is `PipelineStore::load`'s: only
        // the engine's `save` writes the name, so an envelope for this
        // adapter, or for this compiler, carries what `save` put in it.
        let load = unsafe { PipelineStore::load(domain.device(), &adapter, storage) };
        let mut load = std::pin::pin!(load);
        // The mark is a thread's, so each poll carries its own.
        self.pipeline_store = std::future::poll_fn(|task| {
            let _engine = domain.enter();
            load.as_mut().poll(task)
        })
        .await;
    }

    /// Nothing kept yet, and what this run compiles saved to `storage`, for a
    /// context whose stored data could not be read in time: this run compiles
    /// every pipeline, and its warm-up still saves them for the next. Nothing
    /// on a backend that has nothing to keep.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pipeline_cache_cold(&mut self, storage: Arc<dyn flui_platform::Storage>) {
        let _engine = self.domain.enter();
        let adapter = self.adapter.get_info();
        self.pipeline_store = PipelineStore::cold(self.domain.device(), &adapter, storage);
    }

    /// Where the context's pipelines are found: the code kept between runs,
    /// where the device keeps any, and the device's table of what is built.
    pub(super) fn pipeline_source(&self) -> PipelineSource {
        #[cfg(not(target_arch = "wasm32"))]
        let kept = self.pipeline_store.as_ref().map(PipelineStore::code);
        // The browser keeps what WebGPU compiles.
        #[cfg(target_arch = "wasm32")]
        let kept = None;
        PipelineSource::new(kept, self.domain.pipeline_table())
    }

    fn new_warmup(&self) -> PipelineWarmup {
        PipelineWarmup::new(
            Arc::clone(&self.domain),
            self.pipeline_source(),
            self.programs.clone(),
            #[cfg(not(target_arch = "wasm32"))]
            self.pipeline_store.clone(),
            self.can_mipmap_wide,
            self.warm_up_extent,
        )
    }

    /// Queues `orders` for the warm-up, which the device's first order makes
    /// (ADR-0513 §4); nothing while the device is lost or being replaced, or for an application
    /// that turned the warm-up off.
    pub(super) fn order(&mut self, orders: impl IntoIterator<Item = Order>) {
        let _engine = self.domain.enter();
        // A warm-up keeps the code it was made with (`KeptCode`), which may be
        // loaded after a program is registered: with nothing to order there
        // is none yet.
        let mut orders = orders.into_iter().peekable();
        if orders.peek().is_none()
            || !self.warms_pipelines
            || self.rebuilding
            || self.domain.is_lost()
        {
            return;
        }
        if self.warmup.is_none() {
            #[cfg_attr(
                not(all(test, not(target_arch = "wasm32"))),
                expect(unused_mut, reason = "a test has its threads refused")
            )]
            let mut warmup = self.new_warmup();
            #[cfg(all(test, not(target_arch = "wasm32")))]
            if self.faults.warmup_threads_refused {
                warmup.refuse_threads();
            }
            self.warmup = Some(warmup);
        }
        let Some(warmup) = self.warmup.as_mut() else {
            return;
        };
        #[cfg(all(test, not(target_arch = "wasm32")))]
        if self.faults.take_warmup_panic() {
            warmup.panic_in_next_entry();
        }
        warmup.order(orders);
    }

    /// Orders the pipelines the frames of `slot` draw with, read from what
    /// its surface offers before the first frame. A panic is logged and
    /// discarded: no attach, restore or configure fails for the warm-up.
    pub(super) fn warm_slot(&mut self, slot: SlotId) {
        self.warm_contained(|context| {
            #[cfg(test)]
            assert!(
                !context.faults.take_slot_warmup_panic(),
                "injected panic warming a slot's pipelines"
            );
            let formats = match context.slots.get(slot).map(|record| &record.target) {
                Some(ContextSlot::Offscreen(entry)) => Some(SlotFormats {
                    working: entry.format,
                    presented: entry.format,
                }),
                Some(ContextSlot::Standing(entry)) => {
                    let (format, _) = entry.target_format();
                    Some(SlotFormats {
                        working: format,
                        presented: format,
                    })
                }
                Some(ContextSlot::Window(_)) => context
                    .window_slot(slot)
                    .and_then(|(window, gpu)| window.expected_formats(&gpu)),
                None => None,
            };
            if let Some(formats) = formats {
                context.order_formats(slot, formats);
            }
        });
    }

    /// Orders what the frames of the window `slot` draw with in `formats`,
    /// the ones it is about to draw in. It costs a few comparisons where they
    /// were ordered before.
    pub(super) fn warm_frame(&mut self, slot: SlotId, formats: SlotFormats) {
        self.warm_contained(|context| context.order_formats(slot, formats));
    }

    fn warm_contained(&mut self, order: impl FnOnce(&mut Self)) {
        if self.rebuilding || self.domain.is_lost() {
            return;
        }
        let mut caught = FirstPanic::new();
        caught.contain(|| order(self));
        if let Some(caught) = caught.into_caught() {
            crate::error::log_contained(
                caught,
                "warming a slot's pipelines panicked; its frames build what was not reached",
            );
        }
    }

    /// Orders what `slot` draws with in `formats`. An offscreen slot's frames
    /// build what they use, apart from the registered programs and the
    /// overlays: a test or a capture draws a few.
    fn order_formats(&mut self, slot: SlotId, formats: SlotFormats) {
        let Some(record) = self.slots.get_mut(slot) else {
            return;
        };
        let changed = record.formats.replace(formats) != Some(formats);
        let (is_window, draws_often, has_stripes, overlays) = match &record.target {
            ContextSlot::Window(window) => (
                true,
                true,
                window.stripes().is_some(),
                window.debug_overlays(),
            ),
            ContextSlot::Offscreen(entry) => (false, false, false, entry.debug_overlays()),
            // Drawn as a window is, into the image it is shown by.
            ContextSlot::Standing(_) => (false, true, false, flui_foundation::DebugOverlays::NONE),
        };
        let has_overlays = !overlays.is_empty();
        let programs = Order::Programs(formats.working, self.programs.version());
        let presentation = Order::Presentation(formats.presented);
        let frames = Order::Frames(formats.working);
        let overlays = Order::Overlays(formats.presented);
        // In one call, so that the threads of a new warm-up do not run out between two of them.
        self.order(
            std::iter::once(programs)
                .chain(is_window.then_some(presentation))
                .chain(draws_often.then_some(frames))
                .chain(has_stripes.then_some(Order::Stripes(formats.working)))
                .chain(has_overlays.then_some(overlays)),
        );
        if changed {
            self.forget_undrawn_formats();
        }
    }

    /// The formats the attached slots draw in, and the one a renderer without
    /// a slot yet said it will.
    fn drawn_formats(&self) -> SmallVec<[wgpu::TextureFormat; 4]> {
        let of_slots = self
            .slots
            .iter()
            .filter_map(|(_, record)| record.formats)
            .flat_map(|formats| [formats.working, formats.presented]);
        self.capture_format.into_iter().chain(of_slots).collect()
    }

    /// Says that captures will be taken in `format`, so that a program
    /// registered before the first of them is built for it.
    pub(crate) fn expect_captures(&mut self, format: wgpu::TextureFormat) {
        self.capture_format = Some(format);
    }

    /// Lets the queue go of the formats no slot draws in any more.
    pub(super) fn forget_undrawn_formats(&mut self) {
        let formats = self.drawn_formats();
        if let Some(warmup) = self.warmup.as_mut() {
            warmup.keep_formats(&formats);
        }
    }

    /// Orders the registered programs in every format a slot draws in.
    fn order_programs(&mut self) {
        let version = self.programs.version();
        let formats: SmallVec<[wgpu::TextureFormat; 4]> = self
            .slots
            .iter()
            .filter_map(|(_, record)| record.formats)
            .map(|formats| formats.working)
            .chain(self.capture_format)
            .collect();
        self.order(
            formats
                .into_iter()
                .map(|format| Order::Programs(format, version)),
        );
    }

    /// Orders for every slot what its frames draw with on a device that has
    /// just been installed.
    pub(super) fn warm_every_slot(&mut self) {
        let attached: Vec<SlotId> = self.slots.iter().map(|(id, _)| id).collect();
        for slot in attached {
            self.warm_slot(slot);
        }
    }

    /// Orders once more what every slot draws in, on the device whose table
    /// was emptied and whose warm-up was let go with it.
    pub(super) fn order_again(&mut self) {
        let drawn: SmallVec<[(SlotId, SlotFormats); 4]> = self
            .slots
            .iter()
            .filter_map(|(id, record)| Some((id, record.formats?)))
            .collect();
        for (slot, formats) in drawn {
            self.warm_frame(slot, formats);
        }
    }

    /// Check out the shared painter retargeted to `format` and `size`.
    pub(super) fn take_painter(
        &mut self,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Box<FramePainter> {
        if self.painter.is_none() {
            #[cfg(test)]
            {
                self.faults.builds.glyph_atlases += 1;
            }
            let mut painter = Box::new(FramePainter::with_source(
                Arc::clone(&self.domain),
                self.pipeline_source(),
                self.programs.clone(),
                format,
                size,
            ));
            // A painter after a panicked one takes over the ledger that still
            // counts the windows' retained images.
            if let Some(kept) = self.kept_memory.take() {
                *painter.memory_mut() = kept;
            }
            painter.memory_mut().set_explicit_budget(self.memory_budget);
            if let Some(host) = &self.host_glyphs {
                painter.set_host_glyphs(Arc::clone(host));
            }
            self.painter = Some(painter);
            #[cfg(test)]
            if self.faults.take_setup_refusal() {
                crate::tests::support::refused_allocation(self.domain.device());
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
        painter.retarget(format);
        // A window frame sets its window's headroom and stripes; any other frame has none.
        painter.sample_images_for(1.0);
        painter.draw_text_for(None);
        self.painter
            .take()
            .expect("BUG: the painter was put in place above")
    }

    /// Drops `painter`, whose frame unwound, under `caught`, and keeps the
    /// ledger that counts the windows' retained images. Its pipelines are
    /// the device's: the next painter finds them (ADR-0513 §2). Answers whether
    /// it went without a panic of its own.
    pub(super) fn drop_torn_painter(
        &mut self,
        mut painter: Box<FramePainter>,
        caught: &mut FirstPanic,
    ) -> bool {
        self.painter_reports.gather(&mut painter);
        // The painter's holders go with it, and what they charged; the
        // windows' retained images stay, counted by the ledger kept here.
        self.kept_memory = Some(painter.take_surviving_ledger());
        #[cfg(test)]
        let cleanup_panics = self.faults.take_cleanup_panic();
        let dropped = caught.contain(|| {
            drop(painter);
            #[cfg(test)]
            assert!(!cleanup_panics, "injected panic dropping a torn painter");
        });
        dropped.is_some()
    }

    /// Registers `draws`' program, whose pipelines are built ahead of the
    /// frames that draw it, in every format a slot of this context draws in,
    /// and kept through a memory trim and a device rebuild until
    /// [`Self::unregister_fragment_program`] (ADR-0513 §5). Draws of a
    /// program registered before take its place, and the pipelines only the
    /// earlier draws asked for go.
    ///
    /// It builds nothing and waits for nothing: the pipelines go to the head
    /// of the warm-up's queue, and a frame that draws the program before its
    /// turn waits for the build under way or builds it. On the web
    /// [`Self::step_warmup`] builds them.
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`](crate::error::Error::InvalidFragmentShader)
    /// when `naga` rejects the program, and
    /// [`Error::RegisteredProgramLimit`](crate::error::Error::RegisteredProgramLimit)
    /// when the context keeps [`crate::MAX_REGISTERED_PROGRAMS`] other
    /// programs; nothing is registered then.
    pub fn register_fragment_program(&mut self, draws: ProgramDraws) -> Result<()> {
        let _engine = self.domain.enter();
        let program = draws.program();
        crate::pipelines::fragment_program::validate_program(program)?;
        self.programs.register(draws)?;
        self.follow_registrations();
        self.order_programs();
        Ok(())
    }

    /// Lets go of `program`'s registration and the pipelines it kept;
    /// nothing when it is not registered. A frame that draws it again builds
    /// what it draws with.
    pub fn unregister_fragment_program(&mut self, program: &FragmentProgram) {
        self.programs.unregister(program.id());
        self.follow_registrations();
    }

    /// Has the painter let go of the pipelines the list asks for no more, and
    /// hand it those it built before a program was registered.
    fn follow_registrations(&mut self) {
        if let Some(painter) = self.painter.as_mut() {
            painter.pipelines_mut().follow_registrations();
        }
    }

    /// Builds, for about `budget`, what the context's slots ordered and no
    /// thread builds: on wasm32, which has none, and where the system refused
    /// every one (ADR-0513 §6). A call builds at least one pipeline that was
    /// not ready, when any is left, and answers whether anything is left; a
    /// context whose threads take the queue builds nothing here and answers
    /// `false`.
    ///
    /// On wasm32 the executor's turn that drew calls it with a 2 ms budget.
    pub fn step_warmup(&mut self, budget: web_time::Duration) -> bool {
        let _engine = self.domain.enter();
        if self.rebuilding || self.domain.is_lost() {
            return false;
        }
        self.warmup
            .as_mut()
            .is_some_and(|warmup| warmup.step(budget))
    }

    /// Orders what a window drawing in `format` would, for a warm-up that
    /// starts no thread, and the programs registered from now on.
    #[cfg(feature = "testing")]
    pub(crate) fn order_frames_on_no_thread(&mut self, format: wgpu::TextureFormat) {
        if self.warmup.is_none() {
            self.warmup = Some(self.new_warmup().without_threads());
        }
        self.expect_captures(format);
        self.order_programs();
        self.order([Order::Frames(format)]);
    }
}

/// The slice of a frame the web's executor gives [`GpuContext::step_warmup`]
/// after each turn that drew (ADR-0456 §4): an eighth of a 60 Hz frame.
#[cfg(target_arch = "wasm32")]
pub(super) const STEP_AFTER_A_FRAME: web_time::Duration = web_time::Duration::from_millis(2);
