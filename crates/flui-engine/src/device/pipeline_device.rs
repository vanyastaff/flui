//! The one seam through which render pipelines are created (ADR-0456 §5,
//! ADR-0458 §3 M7).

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
