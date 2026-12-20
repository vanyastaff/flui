//! Test-only build counters and fault-injection hooks for [`GpuContext`].

use std::cell::Cell;

use crate::{
    error::Result,
    gpu_context::{
        GpuContext,
        rebuild::{DeviceRecipe, offscreen_device},
    },
    painter::{SubmitFault, SubmitFaults},
};

/// What a context has built over its life, read by the tests that pin the
/// sharing ADR-0305 §1 decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ContextBuilds {
    /// Devices requested: one per context.
    pub(crate) devices: usize,
    /// Glyph atlases built: one per painter the context built.
    pub(crate) glyph_atlases: usize,
    /// Pipeline sets built: one per painter and per further target format.
    pub(crate) pipeline_sets: usize,
}

/// Consolidated test-only counters and fault-injection flags for [`GpuContext`].
pub(super) struct ContextFaults {
    pub(super) builds: ContextBuilds,
    pub(super) texture_flushes: Cell<usize>,
    pub(super) texture_writes: usize,
    /// The submission faults armed for the next slot frames; lent to the
    /// painter while a frame draws (`GpuContext::draw_slot`).
    submits: SubmitFaults,
    panic_in_next_setup: bool,
    panic_in_next_draw_setup: bool,
    #[cfg(not(target_arch = "wasm32"))]
    panic_in_warmup: bool,
    panic_in_slot_warmup: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) worker_thread_refused: bool,
    panic_in_next_cleanup: bool,
    panic_in_next_detach: bool,
    rebuilds_failing: u32,
    #[cfg(not(target_arch = "wasm32"))]
    request_hold: Option<std::sync::mpsc::Receiver<()>>,
    /// A fault the next slot's first waiting upload raises
    /// (`KeptTextures::refuse_next_upload`).
    upload_fault: Option<flui_foundation::GpuFault>,
    /// The next slot's uploads panic once they ran.
    panic_after_uploads: bool,
    /// The next painter setup makes an allocation the device refuses.
    refuse_in_next_setup: bool,
    /// Every surface is one the adapter presents to (`SlotDevice::any_surface`).
    pub(super) any_surface: bool,
    /// Deferred error-scope futures collected from frames while error scopes
    /// were forced on a native test device, driven after the frame settles.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) pending_scope_tasks:
        Vec<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
}

impl ContextFaults {
    pub(super) const fn new() -> Self {
        Self {
            builds: ContextBuilds {
                devices: 1,
                glyph_atlases: 0,
                pipeline_sets: 0,
            },
            texture_flushes: Cell::new(0),
            texture_writes: 0,
            submits: SubmitFaults {
                panics_ahead: 0,
                fail_next: false,
            },
            panic_in_next_setup: false,
            panic_in_next_draw_setup: false,
            #[cfg(not(target_arch = "wasm32"))]
            panic_in_warmup: false,
            panic_in_slot_warmup: false,
            #[cfg(not(target_arch = "wasm32"))]
            worker_thread_refused: false,
            panic_in_next_cleanup: false,
            panic_in_next_detach: false,
            rebuilds_failing: 0,
            #[cfg(not(target_arch = "wasm32"))]
            request_hold: None,
            upload_fault: None,
            panic_after_uploads: false,
            refuse_in_next_setup: false,
            any_surface: false,
            #[cfg(not(target_arch = "wasm32"))]
            pending_scope_tasks: Vec::new(),
        }
    }

    pub(super) fn take_setup_refusal(&mut self) -> bool {
        std::mem::take(&mut self.refuse_in_next_setup)
    }

    pub(super) fn take_upload_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        self.upload_fault.take()
    }

    pub(super) fn take_upload_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_after_uploads)
    }

    pub(super) fn consume_failing_rebuild(&mut self) -> bool {
        if self.rebuilds_failing > 0 {
            self.rebuilds_failing -= 1;
            return true;
        }
        false
    }

    pub(super) fn take_setup_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_next_setup)
    }

    pub(super) fn take_draw_setup_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_next_draw_setup)
    }

    pub(super) fn take_cleanup_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_next_cleanup)
    }

    pub(super) fn take_detach_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_next_detach)
    }

    pub(super) fn take_slot_warmup_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_slot_warmup)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_warmup_panic(&mut self) -> bool {
        std::mem::take(&mut self.panic_in_warmup)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn take_request_hold(&mut self) -> Option<std::sync::mpsc::Receiver<()>> {
        self.request_hold.take()
    }
}

impl GpuContext {
    /// A second context on this one's adapter and instance, its device
    /// requested with `wanted_features`.
    pub(crate) fn twin(
        &self,
        wanted_features: wgpu::Features,
    ) -> impl std::future::Future<Output = Result<Self>> + use<> {
        Self::on_adapter(self.instance.clone(), self.adapter.clone(), wanted_features)
    }

    pub(super) async fn on_adapter(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        wanted_features: wgpu::Features,
    ) -> Result<Self> {
        let (device, queue) = offscreen_device(&adapter, wanted_features).await?;
        let recipe = DeviceRecipe::Offscreen(wanted_features);
        Ok(Self::from_device(instance, adapter, device, queue, recipe))
    }

    /// What this context has built over its life.
    pub(crate) fn builds(&self) -> ContextBuilds {
        self.faults.builds
    }

    pub(crate) fn texture_flushes(&self) -> usize {
        self.faults.texture_flushes.get()
    }

    #[cfg(feature = "testing")]
    pub(crate) fn texture_writes(&self) -> usize {
        self.faults.texture_writes
    }

    /// Whether wgpu created the pipeline cache from stored data; `None`
    /// without a cache.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_pipeline_cache_seeded(&self) -> Option<bool> {
        self.pipeline_store
            .as_ref()
            .map(crate::pipelines::store::PipelineStore::is_seeded)
    }

    /// Whether the pipeline worker owes a library or a format's first set
    /// that no frame has taken.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_warming_up(&self) -> bool {
        self.warmup
            .as_ref()
            .is_some_and(crate::pipelines::warmup::PipelineWarmup::owes_a_first_set)
    }

    /// Wait until the pipeline worker has built everything ordered so far.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn finish_warmup(&mut self) {
        if let Some(warmup) = self.warmup.as_mut() {
            warmup.settle();
        }
    }

    /// Wait for the pipeline worker to build everything ordered so far, its
    /// saves included, and end it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn join_warmup(&mut self) {
        self.finish_warmup();
        self.warmup = None;
    }

    /// Orders every pipeline `format`'s set leaves to first use and waits for
    /// the worker to build them.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn warm_every_key(&mut self, format: wgpu::TextureFormat) {
        self.warm_pipelines(format, crate::pipelines::WarmupScope::EveryKey);
        self.finish_warmup();
    }

    /// Put this context on a fresh domain over the same device whose ledger
    /// admits at most `submissions` unretired submissions.
    #[cfg(feature = "testing")]
    pub(crate) fn limit_submissions(&mut self, submissions: usize) {
        use std::sync::Arc;

        let limits = crate::device::domain::PreparedIrLimits {
            submissions,
            ..crate::device::domain::PreparedIrLimits::default()
        };
        self.domain = crate::device::domain::DeviceDomain::with_limits(
            Arc::clone(self.domain.device()),
            Arc::clone(self.domain.queue()),
            limits,
        );
    }

    pub(crate) fn panic_in_next_frame(&mut self) {
        self.panic_in_next_frames(1);
    }

    pub(crate) fn panic_in_next_frames(&mut self, frames: u32) {
        self.faults.submits.panics_ahead = frames;
    }

    pub(crate) fn fail_next_frame(&mut self) {
        self.faults.submits.fail_next = true;
    }

    pub(crate) fn panic_in_next_setup(&mut self) {
        self.faults.panic_in_next_setup = true;
    }

    /// The next frame panics after its painter is checked out and its draw
    /// began, before the frame runs.
    #[cfg(feature = "testing")]
    pub(crate) fn panic_in_next_draw_setup(&mut self) {
        self.faults.panic_in_next_draw_setup = true;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn panic_in_next_warmup(&mut self) {
        self.faults.panic_in_warmup = true;
    }

    #[cfg(feature = "testing")]
    pub(crate) fn panic_in_next_slot_warmup(&mut self) {
        self.faults.panic_in_slot_warmup = true;
    }

    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn refuse_worker_thread(&mut self) {
        self.faults.worker_thread_refused = true;
    }

    pub(crate) fn panic_in_next_cleanup(&mut self) {
        self.faults.panic_in_next_cleanup = true;
    }

    /// The next detach panics once the slot's target is released, where
    /// dropping the slot's kept textures or its recordings can unwind.
    #[cfg(feature = "testing")]
    pub(crate) fn panic_in_next_detach(&mut self) {
        self.faults.panic_in_next_detach = true;
    }

    pub(crate) fn lose_device(&self) {
        self.domain.mark_lost();
    }

    /// The next frame's error window records `fault` as it opens, as the
    /// device's handler records an error of the frame's work.
    #[cfg(feature = "testing")]
    pub(crate) fn fault_next_frame(&self, fault: flui_foundation::GpuFault) {
        self.domain.frame_errors().arm(fault);
    }

    /// Forces each managed slot frame on this context's device to push and pop
    /// the three WebGPU error scopes, deferring their resolution until
    /// [`Self::resolve_deferred_error_scopes`] runs after the frame settled.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn force_error_scopes(&self, enabled: bool) {
        self.domain.set_force_error_scopes(enabled);
    }

    /// Drives every deferred error-scope future collected since the last call,
    /// simulating browser WebGPU microtask resolution after a frame settled.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn resolve_deferred_error_scopes(&mut self) {
        let tasks = std::mem::take(&mut self.faults.pending_scope_tasks);
        for task in tasks {
            pollster::block_on(task);
        }
    }

    /// The next slot's first waiting image raises `fault` as it is uploaded:
    /// `Validation` is wgpu's own refusal of the allocation.
    #[cfg(feature = "testing")]
    pub(crate) fn fault_next_upload(&mut self, fault: flui_foundation::GpuFault) {
        self.faults.upload_fault = Some(fault);
    }

    /// The next slot's uploads panic once they ran.
    #[cfg(feature = "testing")]
    pub(crate) fn panic_after_next_uploads(&mut self) {
        self.faults.panic_after_uploads = true;
    }

    /// The next painter setup makes an allocation the device refuses, as a
    /// painter, atlas or pipeline built for a frame can be refused.
    #[cfg(feature = "testing")]
    pub(crate) fn refuse_in_next_setup(&mut self) {
        self.faults.refuse_in_next_setup = true;
    }

    /// Whether the presentation blitter holds a pipeline, which a `Critical`
    /// reclaim lets go.
    #[cfg(feature = "testing")]
    pub(crate) fn blit_holds_pipelines(&self) -> bool {
        self.blit
            .as_ref()
            .is_some_and(crate::blit::SurfaceBlitter::holds_any)
    }

    pub(crate) fn fail_next_rebuilds(&mut self, rebuilds: u32) {
        self.faults.rebuilds_failing = rebuilds;
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn hold_next_device_request(&mut self) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel();
        self.faults.request_hold = Some(held);
        release
    }

    #[cfg_attr(
        target_arch = "wasm32",
        expect(clippy::unused_self, reason = "wasm32 starts no device request")
    )]
    pub(crate) fn await_device_request(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(worker) = self.requested.as_mut() {
            worker.wait();
        }
    }

    /// The namespace of font blob ids the context's painter serves; `None`
    /// while no painter is kept.
    #[cfg(feature = "testing")]
    pub(crate) fn painter_font_source(&self) -> Option<crate::frame::protocol::FontSource> {
        self.painter
            .as_deref()
            .map(crate::painter::FramePainter::font_source)
    }

    /// How many pipelines of registered programs the sets this context
    /// holds keep, in every format.
    #[cfg(feature = "testing")]
    pub(crate) fn registered_program_pipelines(&mut self) -> usize {
        let library = match self.painter.as_mut() {
            Some(painter) => Some(painter.pipelines_mut()),
            None => self.pipelines.as_mut(),
        };
        library.map_or(0, |library| {
            library
                .sets_mut()
                .map(|set| {
                    set.fragment_programs
                        .as_ref()
                        .map_or(0, |cache| cache.registered_pipelines().len())
                })
                .sum::<usize>()
        })
    }

    pub(crate) fn kept_recordings(&mut self) -> Option<usize> {
        self.painter
            .as_mut()
            .map(|painter| painter.recording_cache_work().0)
    }

    /// Lends `painter` the submission faults [`Self::panic_in_next_frames`]
    /// and [`Self::fail_next_frame`] armed, for the frame it draws next.
    pub(super) fn lend_submit_faults(&mut self, painter: &mut crate::painter::FramePainter) {
        painter.lend_submit_faults(std::mem::take(&mut self.faults.submits));
    }

    /// Takes back from `painter` the submission faults its frame did not
    /// meet, armed again for the next frame.
    pub(super) fn take_back_submit_faults(&mut self, painter: &mut crate::painter::FramePainter) {
        self.faults.submits = painter.take_submit_faults();
    }
}

/// Asks `device` for a texture of no texels, which wgpu refuses as a
/// `Validation` error handed to the device's handler.
pub(super) fn refused_allocation(device: &wgpu::Device) {
    let _refused = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("refused allocation"),
        size: wgpu::Extent3d {
            width: 0,
            height: 0,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
}

#[test]
fn context_faults_counts_off_panics_errors_and_rebuilds() {
    let mut faults = ContextFaults::new();
    assert_eq!(
        faults.builds,
        ContextBuilds {
            devices: 1,
            glyph_atlases: 0,
            pipeline_sets: 0,
        }
    );
    assert_eq!(faults.submits.take(), None);
    assert!(!faults.consume_failing_rebuild());

    faults.submits.panics_ahead = 2;
    faults.submits.fail_next = true;
    assert_eq!(faults.submits.take(), Some(SubmitFault::Panic));
    assert_eq!(faults.submits.take(), Some(SubmitFault::Panic));
    assert_eq!(faults.submits.take(), Some(SubmitFault::Error));
    assert_eq!(faults.submits.take(), None);

    faults.rebuilds_failing = 2;
    assert!(faults.consume_failing_rebuild());
    assert!(faults.consume_failing_rebuild());
    assert!(!faults.consume_failing_rebuild());

    faults.panic_in_next_setup = true;
    faults.panic_in_next_cleanup = true;
    faults.panic_in_slot_warmup = true;
    faults.panic_in_next_detach = true;
    assert!(faults.take_setup_panic());
    assert!(!faults.take_setup_panic());
    assert!(faults.take_cleanup_panic());
    assert!(!faults.take_cleanup_panic());
    assert!(faults.take_slot_warmup_panic());
    assert!(!faults.take_slot_warmup_panic());
    assert!(faults.take_detach_panic());
    assert!(!faults.take_detach_panic());
}
