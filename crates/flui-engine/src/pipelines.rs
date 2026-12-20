//! Render pipelines: the per-key variants of the shape pipeline, the set of
//! pipelines a painter owns, the gradient and shadow pipelines, the device
//! they are created on, and the driver's pipeline cache that is stored between
//! runs and warmed on a worker.

pub(crate) mod deferred;
pub(crate) mod effects;
pub(crate) mod external_yuv;
pub(crate) mod filters;
pub(crate) mod fragment_program;
pub(crate) mod library;
pub(crate) mod registered;
pub(crate) mod runs;
pub(crate) mod samplers;
pub(crate) mod set;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod store;
pub(crate) mod textures;
pub(crate) mod unit_quad;
pub(crate) mod variants;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod warmup;

use std::cell::Cell;

/// A device, the pipeline cache its pipelines are created through, and
/// where a build a frame asked for is counted (ADR-0456 §5).
///
/// The only caller of `wgpu::Device::create_render_pipeline` is
/// [`Self::create_render_pipeline`], so no site creates a pipeline outside
/// the driver's cache or the frame's count; clippy refuses the direct call
/// (`clippy.toml`, `disallowed-methods`).
#[derive(Clone, Copy)]
pub(crate) struct PipelineDevice<'a> {
    device: &'a wgpu::Device,
    cache: Option<&'a wgpu::PipelineCache>,
    /// The count of builds a frame asked for; `None` ahead of any frame.
    demanded: Option<&'a Cell<u32>>,
}

impl<'a> PipelineDevice<'a> {
    /// `device`, building ahead of the frame that draws with the pipeline:
    /// a warm-up, the construction of a context or of a painter. `cache`
    /// must be one `device` created.
    pub(crate) fn ahead(device: &'a wgpu::Device, cache: Option<&'a wgpu::PipelineCache>) -> Self {
        Self {
            device,
            cache,
            demanded: None,
        }
    }

    /// `device`, building because a frame under way needs the pipeline now:
    /// each build adds one to `demanded`, which the frame's report reads as
    /// `RasterCounters::pipeline_builds`. `cache` must be one `device`
    /// created.
    pub(crate) fn on_frame(
        device: &'a wgpu::Device,
        cache: Option<&'a wgpu::PipelineCache>,
        demanded: &'a Cell<u32>,
    ) -> Self {
        Self {
            device,
            cache,
            demanded: Some(demanded),
        }
    }

    /// `device` without a pipeline cache, building ahead of any frame.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn uncached(device: &'a wgpu::Device) -> Self {
        Self::ahead(device, None)
    }

    /// The device the pipelines are created on.
    pub(crate) fn device(self) -> &'a wgpu::Device {
        self.device
    }

    /// The cache, for a structure that creates pipelines on first use and
    /// keeps it until then.
    pub(crate) fn owned_cache(self) -> Option<wgpu::PipelineCache> {
        self.cache.cloned()
    }

    /// Creates the pipeline `descriptor` describes through this device's
    /// pipeline cache, and counts it when a frame asked for it.
    ///
    /// The cache is this seam's to name: a descriptor leaves its `cache`
    /// field `None`, and what it holds there is replaced.
    pub(crate) fn create_render_pipeline(
        self,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let descriptor = wgpu::RenderPipelineDescriptor {
            cache: self.cache,
            ..descriptor.clone()
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0456 §5: the one site that creates a render pipeline"
        )]
        let pipeline = self.device.create_render_pipeline(&descriptor);
        // Counted once the pipeline exists: a create that unwinds (wgpu's
        // error handler) built none, and the frame that asks again counts
        // its own.
        if let Some(demanded) = self.demanded {
            demanded.set(demanded.get().saturating_add(1));
        }
        pipeline
    }
}
/// How much of a format's key space a warm-up builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum WarmupScope {
    /// The set a first frame draws with; what it leaves to first use is
    /// built by the frame that draws it. An offscreen slot's scope: a test
    /// or a capture draws a few frames and pays for what they use.
    FirstFrame,
    /// The set and every pipeline it leaves to first use, so no frame of a
    /// window builds one.
    EveryKey,
}
/// Logs a caught panic that nobody resumes and discards its payload.
///
/// The text is copied and the payload discarded before the event, and the
/// event is contained: a subscriber is user code, and its panic here would
/// become the caller's, whose work the first panic was kept away from.
pub(crate) fn discard_logged(payload: Box<dyn std::any::Any + Send>, what: &'static str) {
    use flui_foundation::panic::{FirstPanic, discard_payload, payload_text};

    let text = payload_text(&*payload)
        .unwrap_or("<non-text payload>")
        .to_owned();
    discard_payload(payload);
    let mut logged = FirstPanic::new();
    logged.contain(|| tracing::error!(panic = text, "{what}"));
    if let Some(payload) = logged.into_payload() {
        discard_payload(payload);
    }
}
