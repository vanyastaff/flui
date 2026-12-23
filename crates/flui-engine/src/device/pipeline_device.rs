//! The one seam through which render pipelines are created (ADR-0456 §5,
//! ADR-0458 §3 M7).

use std::{
    borrow::Cow,
    sync::atomic::{AtomicU32, Ordering},
};

use crate::device::shader_modules::ShaderModules;

/// What the pipelines of one device are created from: the driver's pipeline cache, where the
/// device has one, and the shader modules compiled so far.
///
/// A clone names the same cache and the same modules, so a structure that creates pipelines
/// on first use keeps one until then. The default has no cache and no module yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineSource {
    cache: Option<wgpu::PipelineCache>,
    modules: ShaderModules,
}

/// How many pipelines a frame under way asked for (ADR-0456 §5).
///
/// A frame counts on its own thread. The count is atomic because the pipelines of a set are
/// built side by side (`crate::pipelines::build_pool`), whoever asked for the set.
#[derive(Debug, Default)]
pub(crate) struct BuildCount(AtomicU32);

impl BuildCount {
    pub(crate) const fn new(count: u32) -> Self {
        Self(AtomicU32::new(count))
    }

    pub(crate) fn get(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn set(&self, count: u32) {
        self.0.store(count, Ordering::Relaxed);
    }

    /// The count, which starts again from zero.
    pub(crate) fn take(&self) -> u32 {
        self.0.swap(0, Ordering::Relaxed)
    }

    fn add_one(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// A copy counts on from the same number, apart from the original.
impl Clone for BuildCount {
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

impl PipelineSource {
    pub(crate) fn new(cache: Option<&wgpu::PipelineCache>, modules: &ShaderModules) -> Self {
        Self {
            cache: cache.cloned(),
            modules: modules.clone(),
        }
    }

    /// `device`, building ahead of the frame that draws with the pipeline:
    /// a warm-up, the construction of a context or of a painter. It must be
    /// the device this source was filled on.
    pub(crate) fn ahead<'a>(&'a self, device: &'a wgpu::Device) -> PipelineDevice<'a> {
        PipelineDevice {
            device,
            source: self,
            demanded: None,
        }
    }

    /// `device`, building because a frame under way needs the pipeline now:
    /// each build adds one to `demanded`, which the frame's report reads as
    /// `RasterCounters::pipeline_builds`. It must be the device this source
    /// was filled on.
    pub(crate) fn on_frame<'a>(
        &'a self,
        device: &'a wgpu::Device,
        demanded: &'a BuildCount,
    ) -> PipelineDevice<'a> {
        PipelineDevice {
            device,
            source: self,
            demanded: Some(demanded),
        }
    }

    /// The shader modules compiled so far.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn modules(&self) -> &ShaderModules {
        &self.modules
    }
}

/// A device, what its pipelines are created from, and where a build a frame
/// asked for is counted (ADR-0456 §5): [`PipelineSource::ahead`] and
/// [`PipelineSource::on_frame`].
///
/// The only caller of `wgpu::Device::create_render_pipeline` is
/// [`Self::create_render_pipeline`], so no site creates a pipeline outside
/// the driver's cache or the frame's count, and [`Self::shader_module`]
/// compiles each of the engine's shaders once a device; clippy refuses the
/// direct calls (`clippy.toml`, `disallowed-methods`).
#[derive(Clone, Copy)]
pub(crate) struct PipelineDevice<'a> {
    device: &'a wgpu::Device,
    source: &'a PipelineSource,
    /// The count of builds a frame asked for; `None` ahead of any frame.
    demanded: Option<&'a BuildCount>,
}

impl<'a> PipelineDevice<'a> {
    /// The device the pipelines are created on.
    pub(crate) fn device(self) -> &'a wgpu::Device {
        self.device
    }

    /// The source, for a structure that creates pipelines on first use and
    /// keeps it until then.
    pub(crate) fn owned_source(self) -> PipelineSource {
        self.source.clone()
    }

    /// The module of `wgsl`, one of the engine's own shaders: compiled under
    /// `label` the first time any pipeline of the device asks for it.
    pub(crate) fn shader_module(
        self,
        label: &str,
        wgsl: impl Into<Cow<'static, str>>,
    ) -> wgpu::ShaderModule {
        self.source.modules.module(self.device, label, wgsl.into())
    }

    /// Creates the pipeline `descriptor` describes through this device's
    /// pipeline cache, and counts it when a frame asked for it.
    ///
    /// The cache is this seam's to name: a descriptor leaves its `cache`
    /// field `None`, and what it holds there is replaced. Its targets blend
    /// alike and write the same channels, on every backend: GLES 3.0 and
    /// WebGL2 have one blend state for all of a pass's targets
    /// (`DownlevelFlags::INDEPENDENT_BLEND`), and a device that has more would
    /// hide the pipeline they refuse. A debug build holds it.
    pub(crate) fn create_render_pipeline(
        self,
        descriptor: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        debug_assert!(
            targets_blend_alike(descriptor),
            "BUG: the targets of {:?} blend apart, which GLES 3.0 and WebGL2 refuse",
            descriptor.label,
        );
        let descriptor = wgpu::RenderPipelineDescriptor {
            cache: self.source.cache.as_ref(),
            ..descriptor.clone()
        };
        let started = web_time::Instant::now();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0456 §5: the one site that creates a render pipeline"
        )]
        let pipeline = self.device.create_render_pipeline(&descriptor);
        // Counted once the pipeline exists: a create that unwinds (wgpu's
        // error handler) built none, and the frame that asks again counts
        // its own.
        if let Some(demanded) = self.demanded {
            demanded.add_one();
        }
        tracing::debug!(
            label = descriptor.label,
            on_frame = self.demanded.is_some(),
            took = ?started.elapsed(),
            "created a render pipeline"
        );
        // A frame may build dozens, each in a moment, and take seconds.
        crate::executor::pulse::beat();
        pipeline
    }
}

/// Whether every target of `descriptor` has the first one's blend state and
/// write mask.
fn targets_blend_alike(descriptor: &wgpu::RenderPipelineDescriptor<'_>) -> bool {
    let mut targets = descriptor
        .fragment
        .iter()
        .flat_map(|fragment| fragment.targets.iter().flatten())
        .map(|target| (target.blend, target.write_mask));
    let first = targets.next();
    targets.all(|target| Some(target) == first)
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::PipelineSource;

    /// Builds a pipeline over two targets that blend by `blends`.
    fn build_over_two_targets(blends: [wgpu::BlendState; 2]) {
        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let module = gpu.shader_module(
            "two targets",
            "struct Out { @location(0) a: vec4<f32>, @location(1) b: vec4<f32> }
                @vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
                @fragment fn fs() -> Out { return Out(vec4<f32>(1.0), vec4<f32>(1.0)); }",
        );
        let targets = blends.map(|blend| {
            Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })
        });
        let _pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("two targets"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &targets,
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
    }

    #[test]
    fn a_pipeline_whose_targets_blend_alike_is_built() {
        build_over_two_targets([wgpu::BlendState::REPLACE; 2]);
    }

    /// Each pipeline a raster thread builds shows its owner that it gets on: a
    /// first frame on Direct3D 12 builds them for seconds.
    ///
    /// Red-check: leave the beat out of `create_render_pipeline`, and the wait
    /// goes on from its start.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_pipeline_a_raster_thread_builds_is_a_beat() {
        const BEFORE: std::time::Duration = std::time::Duration::from_millis(20);
        let pulse = std::sync::Arc::new(crate::executor::pulse::Pulse::default());
        let asked = web_time::Instant::now();
        std::thread::sleep(BEFORE);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                pulse.is_of_this_thread();
                build_over_two_targets([wgpu::BlendState::REPLACE; 2]);
            });
        });
        let still = pulse.still_since(asked);
        assert!(
            asked.elapsed().saturating_sub(still) >= BEFORE,
            "still for {still:?}"
        );
    }

    /// The device here accepts targets that blend apart, as every desktop one
    /// does, so without the seam's check such a pipeline fails on GLES 3.0
    /// and WebGL2 alone.
    #[test]
    #[should_panic(expected = "blend apart")]
    fn a_pipeline_whose_targets_blend_apart_is_refused_on_every_device() {
        build_over_two_targets([
            wgpu::BlendState::REPLACE,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        ]);
    }
}
