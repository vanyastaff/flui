//! Cached intermediate-to-surface presentation blit.
//! Layer masks and backdrops use ordered painter IR, not this helper.
use crate::device::domain::{DeviceDomain, PreparedCost};
use crate::device::pipeline_device::{BuildCount, PipelineDevice, PipelineSource};
use crate::device::pipeline_table::GroupLayout;
use crate::error::Result;
use std::sync::Arc;
mod copy;
pub(crate) mod overlay;
mod transform;

/// One pipeline that writes a finished frame to a surface: it exists once
/// for each surface format, in the device's table
/// ([`PipelineTable`](crate::device::pipeline_table::PipelineTable)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PresentPipeline {
    /// The working texels as they are.
    Identity,
    /// The working texels converted to the surface's colour space.
    Transform,
    /// The debug marks over the frame (ADR-0459 §4).
    Overlay,
}

impl PresentPipeline {
    /// Finds the pipeline for surfaces of `format`, or builds it.
    pub(crate) fn find(self, gpu: PipelineDevice<'_>, format: wgpu::TextureFormat) {
        let _ = match self {
            Self::Identity => copy::blit_pipeline(gpu, format).0,
            Self::Transform => transform::transform_pipeline(gpu, format).0,
            Self::Overlay => overlay::overlay_pipeline(gpu, format),
        };
    }
}

/// Cached presentation resources for intermediate-to-surface copies and
/// post-composition debug overlays.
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
    overlay_pipelines: rustc_hash::FxHashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
    overlay_buffer: Option<(wgpu::Buffer, u64)>,
    overlay_scratch: Vec<overlay::OverlayQuad>,
    #[cfg(feature = "testing")]
    refuse_next_overlay: bool,
    /// Where the pipelines come from.
    source: PipelineSource,
    /// The pipelines that were not ready when a frame asked, until
    /// [`Self::take_pipeline_builds`] reports them.
    demanded: BuildCount,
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
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: GroupLayout,
    /// 2-slot LRU cache of `(intermediate_texture, bind_group)` matching the
    /// ping-pong pair of `RetainedTarget` (eliminates per-frame `create_view`
    /// and `create_bind_group` on presentation blits).
    cached_bind_groups: crate::resources::small_lru::SmallLru<wgpu::Texture, wgpu::BindGroup, 2>,
}

impl SurfaceBlitter {
    /// Construct the presentation helper on a GPU device no renderer draws
    /// on: it takes the device's error handler. Beside a painter, build it
    /// with [`Self::beside`].
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn new(device: Arc<wgpu::Device>, queue: Arc<wgpu::Queue>) -> Self {
        Self::on_domain(DeviceDomain::new(device, queue))
    }

    /// Construct the presentation helper on `painter`'s device, sharing its
    /// device domain and the record of the device's errors.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn beside(painter: &crate::painter::FramePainter) -> Self {
        Self::on_domain(Arc::clone(painter.domain()))
    }

    /// The presentation helper on `domain`'s device, without a pipeline cache.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn on_domain(domain: Arc<DeviceDomain>) -> Self {
        let source = PipelineSource::new(None, domain.pipeline_table());
        Self::with_domain(domain, source)
    }

    /// The presentation helper on `domain`'s device, its pipelines found in
    /// `source`, which is of that device.
    pub(crate) fn with_domain(domain: Arc<DeviceDomain>, source: PipelineSource) -> Self {
        let device = Arc::clone(domain.device());
        Self {
            domain,
            device,
            blit_pipelines: rustc_hash::FxHashMap::default(),
            transform_pipelines: rustc_hash::FxHashMap::default(),
            overlay_pipelines: rustc_hash::FxHashMap::default(),
            overlay_buffer: None,
            overlay_scratch: Vec::new(),
            #[cfg(feature = "testing")]
            refuse_next_overlay: false,
            source,
            demanded: BuildCount::default(),
        }
    }

    /// How many pipelines were not ready for a frame since this was last
    /// asked, which starts the count again.
    pub(crate) fn take_pipeline_builds(&self) -> u32 {
        self.demanded.take()
    }

    /// Drop cached intermediate-texture bind groups so released retained
    /// targets do not stay pinned in VRAM.
    pub(crate) fn clear_bind_group_cache(&mut self) {
        for entry in self.blit_pipelines.values_mut() {
            entry.cached_bind_groups.clear();
        }
        for entry in self.transform_pipelines.values_mut() {
            entry.clear_bind_group_cache();
        }
    }

    /// Release cached intermediate-texture bind groups under memory pressure,
    /// and at a critical level the overlay's instances. The pipelines are the
    /// device's, whose table holds them whoever lets go of them here.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.clear_bind_group_cache();
        if level == flui_foundation::memory::MemoryPressureLevel::Critical {
            self.overlay_buffer = None;
            self.overlay_scratch.clear();
            self.overlay_scratch.shrink_to_fit();
        }
    }
}
