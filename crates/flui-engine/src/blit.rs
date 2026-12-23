//! Cached intermediate-to-surface presentation blit.
//! Layer masks and backdrops use ordered painter IR, not this helper.
use crate::device::domain::{DeviceDomain, PreparedCost};
use crate::device::pipeline_device::PipelineSource;
use crate::error::Result;
use std::sync::Arc;
mod copy;
pub(crate) mod overlay;
mod transform;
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
    overlay_pipelines: rustc_hash::FxHashMap<wgpu::TextureFormat, overlay::OverlayPipeline>,
    overlay_buffer: Option<(wgpu::Buffer, u64)>,
    overlay_scratch: Vec<overlay::OverlayQuad>,
    #[cfg(feature = "testing")]
    refuse_next_overlay: bool,
    /// Shared nearest-neighbour sampler reused across all swapchain formats
    /// and both presentation blit pipeline kinds.
    sampler: Option<wgpu::Sampler>,
    /// What both kinds of pipeline are created from.
    source: PipelineSource,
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
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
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
        let source = PipelineSource::new(None, domain.shader_modules());
        Self::with_domain(domain, source)
    }

    /// The presentation helper on `domain`'s device, its pipelines created
    /// from `source`, which is of that device.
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
            sampler: None,
            source,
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

    /// Whether any presentation pipeline is built.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn holds_any(&self) -> bool {
        !self.blit_pipelines.is_empty() || !self.transform_pipelines.is_empty()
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
            entry.cached_bind_groups.clear();
        }
        for entry in self.transform_pipelines.values_mut() {
            entry.clear_bind_group_cache();
        }
    }

    /// Lazily create and return the shared nearest sampler reused by both
    /// identity and colour-transform presentation blit paths.
    fn nearest_sampler(&mut self) -> wgpu::Sampler {
        self.sampler
            .get_or_insert_with(|| {
                self.device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("SurfaceBlitter Nearest Sampler"),
                    address_mode_u: wgpu::AddressMode::ClampToEdge,
                    address_mode_v: wgpu::AddressMode::ClampToEdge,
                    address_mode_w: wgpu::AddressMode::ClampToEdge,
                    mag_filter: wgpu::FilterMode::Nearest,
                    min_filter: wgpu::FilterMode::Nearest,
                    mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                    ..Default::default()
                })
            })
            .clone()
    }

    /// Release cached intermediate-texture bind groups under memory pressure.
    pub(crate) fn reclaim(&mut self, level: flui_foundation::memory::MemoryPressureLevel) {
        self.clear_bind_group_cache();
        if level == flui_foundation::memory::MemoryPressureLevel::Critical {
            self.blit_pipelines.clear();
            self.transform_pipelines.clear();
            self.overlay_pipelines.clear();
            self.overlay_buffer = None;
            self.overlay_scratch.clear();
            self.overlay_scratch.shrink_to_fit();
            self.sampler = None;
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
/// (ADR-0456 §5).
fn creator<'a>(
    device: &'a wgpu::Device,
    source: &'a PipelineSource,
    demanded: &'a std::cell::Cell<u32>,
    asked: Asked,
) -> crate::device::pipeline_device::PipelineDevice<'a> {
    match asked {
        Asked::ByFrame => source.on_frame(device, demanded),
        Asked::Ahead => source.ahead(device),
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn nearest_sampler_reused_across_calls_and_cleared_on_critical_reclaim() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let mut blitter = SurfaceBlitter::new(device, queue);
        assert!(blitter.sampler.is_none());

        let s1 = blitter.nearest_sampler();
        let s2 = blitter.nearest_sampler();
        assert_eq!(s1, s2, "shared nearest sampler must be reused");

        blitter.reclaim(flui_foundation::memory::MemoryPressureLevel::Moderate);
        assert!(blitter.sampler.is_some());

        blitter.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
        assert!(blitter.sampler.is_none());
        let s3 = blitter.nearest_sampler();
        assert_ne!(s1, s3, "Critical reclaim forces a fresh nearest sampler");
    }
}
