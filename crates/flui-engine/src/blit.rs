//! Cached intermediate-to-surface presentation blit.
//! Layer masks and backdrops use ordered painter IR, not this helper.
use crate::device::domain::{DeviceDomain, PreparedCost};
use crate::error::Result;
use std::sync::Arc;
mod copy;
mod transform;
/// Cached presentation resources for intermediate-to-surface copies.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports it only under `testing`, for the benches"
    )
)]
pub struct SurfaceBlitter {
    domain: Arc<DeviceDomain>,
    device: Arc<wgpu::Device>,
    /// One per surface format: a context's windows can be configured in
    /// different formats, and a pipeline bakes its target's.
    blit_pipelines: rustc_hash::FxHashMap<wgpu::TextureFormat, BlitPipeline>,
    transform_pipelines: rustc_hash::FxHashMap<wgpu::TextureFormat, transform::TransformPipeline>,
    /// The driver's pipeline cache both kinds of pipeline are created through.
    driver_cache: Option<wgpu::PipelineCache>,
    /// The pipelines a frame built because no attach had built them for its
    /// format, until [`Self::take_pipeline_builds`] reports them.
    demanded: std::cell::Cell<u32>,
}

impl std::fmt::Debug for SurfaceBlitter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceBlitter")
            .field("blit_pipelines", &self.blit_pipelines.len())
            .field("transform_pipelines", &self.transform_pipelines.len())
            .finish_non_exhaustive()
    }
}
struct BlitPipeline {
    pipeline: Arc<wgpu::RenderPipeline>,
    bind_group_layout: Arc<wgpu::BindGroupLayout>,
    /// Nearest-neighbour sampler — cached because its parameters never change.
    sampler: Arc<wgpu::Sampler>,
    /// Fullscreen-quad vertex buffer — cached because its contents never change.
    vertex_buffer: Arc<wgpu::Buffer>,
    /// 2-slot LRU cache of `(intermediate_texture, bind_group)` matching the
    /// ping-pong pair of `RetainedTarget` (eliminates per-frame `create_view`
    /// and `create_bind_group` on presentation blits).
    cached_bind_groups: [Option<(wgpu::Texture, wgpu::BindGroup)>; 2],
}

impl SurfaceBlitter {
    /// Construct the presentation helper with a shared GPU device.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Self {
        Self::with_domain(DeviceDomain::new(device, queue), None)
    }
    /// The presentation helper on `domain`'s device, its pipelines created
    /// through `driver_cache`, one the device created.
    pub(crate) fn with_domain(
        domain: Arc<DeviceDomain>,
        driver_cache: Option<wgpu::PipelineCache>,
    ) -> Self {
        let device = Arc::clone(domain.device());
        Self {
            domain,
            device,
            blit_pipelines: rustc_hash::FxHashMap::default(),
            transform_pipelines: rustc_hash::FxHashMap::default(),
            driver_cache,
            demanded: std::cell::Cell::new(0),
        }
    }

    /// Builds both the identity and the colour-transform presentation
    /// pipelines for `format` at a slot's attach, ahead of its first frame,
    /// so they are no frame's build: neither is counted, however this ends.
    pub(crate) fn warm_format(&mut self, format: wgpu::TextureFormat) {
        let _ = self.blit_pipeline(format, Asked::Ahead);
        let _ = self.transform_pipeline(format, Asked::Ahead);
    }

    /// Whether both presentation pipelines of `format` are built.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds(&self, format: wgpu::TextureFormat) -> bool {
        self.blit_pipelines.contains_key(&format) && self.transform_pipelines.contains_key(&format)
    }

    /// The pipelines frames built since this was last asked, which starts
    /// the count again.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.demanded.replace(0)
    }

    /// Drop cached intermediate-texture bind groups so released retained
    /// targets do not stay pinned in VRAM.
    pub(crate) fn clear_bind_group_cache(&mut self) {
        for entry in self.blit_pipelines.values_mut() {
            entry.cached_bind_groups = [None, None];
        }
        for entry in self.transform_pipelines.values_mut() {
            entry.clear_bind_group_cache();
        }
    }

    /// Release cached intermediate-texture bind groups under memory pressure.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.clear_bind_group_cache();
        if level == flui_foundation::memory::MemoryPressureLevel::Critical {
            self.blit_pipelines.clear();
            self.transform_pipelines.clear();
        }
    }
}
/// Who asks for a presentation pipeline.
#[derive(Clone, Copy)]
enum Asked {
    /// A frame under way, whose report counts the build.
    ByFrame,
    /// A slot's attach, ahead of its frames: no frame's build.
    Ahead,
}

/// The device a presentation pipeline is created on for whoever `asked`
/// (ADR-0420 §1).
fn creator<'a>(
    device: &'a wgpu::Device,
    cache: Option<&'a wgpu::PipelineCache>,
    demanded: &'a std::cell::Cell<u32>,
    asked: Asked,
) -> crate::pipelines::PipelineDevice<'a> {
    match asked {
        Asked::ByFrame => crate::pipelines::PipelineDevice::on_frame(device, cache, demanded),
        Asked::Ahead => crate::pipelines::PipelineDevice::ahead(device, cache),
    }
}

/// Vertex for fullscreen quad rendering
///
/// Used by the intermediate-to-surface presentation blit.
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct FullscreenVertex {
    pub position: [f32; 2],
    pub tex_coords: [f32; 2],
}

impl FullscreenVertex {
    /// Create fullscreen quad vertices
    ///
    /// Returns 6 vertices forming 2 triangles that cover the entire screen.
    pub(crate) fn fullscreen_quad() -> [Self; 6] {
        [
            // Triangle 1
            Self {
                position: [-1.0, -1.0],
                tex_coords: [0.0, 1.0],
            },
            Self {
                position: [1.0, -1.0],
                tex_coords: [1.0, 1.0],
            },
            Self {
                position: [-1.0, 1.0],
                tex_coords: [0.0, 0.0],
            },
            // Triangle 2
            Self {
                position: [-1.0, 1.0],
                tex_coords: [0.0, 0.0],
            },
            Self {
                position: [1.0, -1.0],
                tex_coords: [1.0, 1.0],
            },
            Self {
                position: [1.0, 1.0],
                tex_coords: [1.0, 0.0],
            },
        ]
    }
}
