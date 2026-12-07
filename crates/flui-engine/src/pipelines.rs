//! Render pipelines: the per-key variants of the shape pipeline, the set of
//! pipelines a painter owns, the gradient and shadow pipelines, the device
//! they are created on, and the driver's pipeline cache that is stored between
//! runs and warmed on a worker.

pub(crate) mod effects;
pub(crate) mod fragment_program;
pub(crate) mod set;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod store;
pub(crate) mod variants;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod warmup;

/// A device and the pipeline cache its pipelines are created through.
#[derive(Clone, Copy)]
pub(crate) struct PipelineDevice<'a> {
    device: &'a wgpu::Device,
    cache: Option<&'a wgpu::PipelineCache>,
}

impl<'a> PipelineDevice<'a> {
    /// `device`, creating its pipelines through `cache`, which must be one
    /// `device` created.
    pub(crate) fn new(device: &'a wgpu::Device, cache: Option<&'a wgpu::PipelineCache>) -> Self {
        Self { device, cache }
    }

    /// `device` without a pipeline cache.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn uncached(device: &'a wgpu::Device) -> Self {
        Self::new(device, None)
    }

    /// The device the pipelines are created on.
    pub(crate) fn device(self) -> &'a wgpu::Device {
        self.device
    }

    /// The `cache` of a `wgpu::RenderPipelineDescriptor`.
    pub(crate) fn cache(self) -> Option<&'a wgpu::PipelineCache> {
        self.cache
    }

    /// The cache, for a structure that creates pipelines on first use and
    /// keeps it until then.
    pub(crate) fn owned_cache(self) -> Option<wgpu::PipelineCache> {
        self.cache.cloned()
    }
}
