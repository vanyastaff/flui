//! The one seam through which layouts, shaders and render pipelines are created
//! (ADR-0513 §1, ADR-0456 §5, ADR-0458 §3 M7).

use std::{borrow::Cow, cell::Cell};

use crate::device::{
    built_once::Found,
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_table::{GroupLayout, PipelineLayout, PipelineTable},
    shader::Shader,
};

/// What the pipelines of one device are created from: the driver's pipeline cache, where the
/// device has one, and the table of what the device has already.
///
/// A clone names the same cache and the same table, so a structure that creates pipelines
/// on first use keeps one until then. The default has no cache and an empty table.
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineSource {
    cache: Option<wgpu::PipelineCache>,
    table: PipelineTable,
}

/// How many pipelines were not ready when a frame under way asked for them (ADR-0513 §3).
#[derive(Clone, Debug, Default)]
pub(crate) struct BuildCount(Cell<u32>);

impl BuildCount {
    /// The count, which starts again from zero.
    pub(crate) fn take(&self) -> u32 {
        self.0.take()
    }

    fn add_one(&self) {
        self.0.set(self.0.get().saturating_add(1));
    }
}

impl PipelineSource {
    pub(crate) fn new(cache: Option<&wgpu::PipelineCache>, table: &PipelineTable) -> Self {
        Self {
            cache: cache.cloned(),
            table: table.clone(),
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

    /// `device`, asked because a frame under way needs the pipeline now:
    /// each one that is not ready adds one to `demanded`, which the frame's
    /// report reads as `RasterCounters::pipeline_builds`. It must be the
    /// device this source was filled on.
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

    /// What the device has of layouts, shaders and pipelines.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn table(&self) -> &PipelineTable {
        &self.table
    }
}

/// A device, what its pipelines are created from, and where a pipeline a frame
/// had to wait for is counted: [`PipelineSource::ahead`] and
/// [`PipelineSource::on_frame`].
///
/// Every layout, shader and pipeline of the engine is asked for here, so none
/// is created twice on a device, and none outside the driver's cache or the
/// frame's count; clippy refuses the direct calls (`clippy.toml`,
/// `disallowed-methods`).
#[derive(Clone, Copy)]
pub(crate) struct PipelineDevice<'a> {
    device: &'a wgpu::Device,
    source: &'a PipelineSource,
    /// Where a pipeline that was not ready for a frame is counted; `None`
    /// ahead of any frame.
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

    /// The shader of `wgsl`, one of the engine's own: the same one whichever pipeline of the
    /// device asks, called `label` by the first. It is compiled with the first pipeline created
    /// from it.
    pub(crate) fn shader(self, label: &str, wgsl: impl Into<Cow<'static, str>>) -> Shader {
        self.source.table.shaders().shader(label, wgsl.into())
    }

    /// The layout of a bind group of `entries`: created under `label` the
    /// first time any pipeline of the device asks for one with these entries.
    pub(crate) fn bind_group_layout(
        self,
        label: &str,
        entries: &[wgpu::BindGroupLayoutEntry],
    ) -> GroupLayout {
        self.source.table.group_layout(self.device, label, entries)
    }

    /// The layout of a pipeline that binds `groups`: created under `label`
    /// the first time any pipeline of the device asks for one of these groups.
    pub(crate) fn pipeline_layout(
        self,
        label: &str,
        groups: &[Option<&GroupLayout>],
    ) -> PipelineLayout {
        self.source
            .table
            .pipeline_layout(self.device, label, groups)
    }

    /// The pipeline `descriptor` describes over `layout`: the one the device
    /// has, or a new one created through its pipeline cache. Where another
    /// thread is creating it, this one waits for that.
    pub(crate) fn render_pipeline(
        self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let started = web_time::Instant::now();
        let (pipeline, found) = self.source.table.render_pipeline(layout, descriptor, || {
            #[cfg(all(test, feature = "testing"))]
            self.source
                .table
                .watch
                .begins(self.device, descriptor.label);
            self.create(layout, descriptor)
        });
        self.report(descriptor.label, found, started);
        pipeline
    }

    /// Creates the pipeline `descriptor` describes over `layout` for a table of its own
    /// (`ProgramTable`) or for a cache that lets it go again: an
    /// application's program. Whoever asks reports how the pipeline was
    /// found ([`Self::report`]).
    ///
    /// Its targets blend alike and write the same channels, on every backend:
    /// GLES 3.0 and WebGL2 have one blend state for all of a pass's targets
    /// (`DownlevelFlags::INDEPENDENT_BLEND`), and a device that has more would
    /// hide the pipeline they refuse. A debug build holds it.
    pub(crate) fn create(
        self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        debug_assert!(
            targets_blend_alike(descriptor),
            "BUG: the targets of {:?} blend apart, which GLES 3.0 and WebGL2 refuse",
            descriptor.label,
        );
        let module_of = |stage: Stage<'_>| {
            let (module, _found) = stage.shader.module(self.device);
            #[cfg(all(test, feature = "testing"))]
            if _found == Found::Built {
                self.source.table.watch.compiled(stage.shader.wgsl());
            }
            module
        };
        let vertex_module = module_of(descriptor.vertex);
        let fragment_module = descriptor.fragment.map(|(stage, _)| module_of(stage));
        let fragment = descriptor.fragment.zip(fragment_module.as_ref());
        let descriptor = wgpu::RenderPipelineDescriptor {
            label: Some(descriptor.label),
            layout: Some(&layout.0),
            vertex: wgpu::VertexState {
                module: &vertex_module,
                entry_point: Some(descriptor.vertex.entry_point),
                compilation_options: descriptor.vertex.options(),
                buffers: descriptor.buffers,
            },
            fragment: fragment.map(|((stage, targets), module)| wgpu::FragmentState {
                module,
                entry_point: Some(stage.entry_point),
                compilation_options: stage.options(),
                targets,
            }),
            primitive: descriptor.primitive,
            depth_stencil: descriptor.depth_stencil.clone(),
            multisample: descriptor.multisample,
            multiview_mask: None,
            cache: self.source.cache.as_ref(),
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0456 §5: the one site that creates a render pipeline"
        )]
        self.device.create_render_pipeline(&descriptor)
    }

    /// Counts a pipeline that was not ready for a frame, and says how long the
    /// frame, or the warm-up, took to have it. It runs once the pipeline is
    /// there and its place is let go: a subscriber is an application's code.
    /// A create that unwinds (wgpu's error handler) is not counted.
    pub(crate) fn report(self, label: &str, found: Found, started: web_time::Instant) {
        if found == Found::Ready {
            return;
        }
        if let Some(demanded) = self.demanded {
            demanded.add_one();
        }
        // A frame may build dozens, each in a moment, and take seconds.
        crate::pulse::beat();
        tracing::debug!(
            label,
            counted = self.demanded.is_some(),
            awaited = found == Found::Awaited,
            took = ?started.elapsed(),
            "a render pipeline was not ready"
        );
    }
}

/// Whether every target of `descriptor` has the first one's blend state and
/// write mask.
fn targets_blend_alike(descriptor: &PipelineDescriptor<'_>) -> bool {
    let mut targets = descriptor
        .fragment
        .iter()
        .flat_map(|(_, targets)| targets.iter().flatten())
        .map(|target| (target.blend, target.write_mask));
    let first = targets.next();
    targets.all(|target| Some(target) == first)
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::{PipelineDescriptor, PipelineSource, Stage};

    /// Builds a pipeline over two targets that blend by `blends`.
    fn build_over_two_targets(blends: [wgpu::BlendState; 2]) {
        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let shader = gpu.shader(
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
        let _pipeline = gpu.render_pipeline(
            &gpu.pipeline_layout("two targets", &[]),
            &PipelineDescriptor {
                label: "two targets",
                vertex: Stage::new(&shader, "vs"),
                buffers: &[],
                fragment: Some((Stage::new(&shader, "fs"), &targets)),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
            },
        );
    }

    #[test]
    fn a_pipeline_whose_targets_blend_alike_is_built() {
        build_over_two_targets([wgpu::BlendState::REPLACE; 2]);
    }

    /// Each pipeline a raster thread builds shows its owner that it gets on: a
    /// first frame on Direct3D 12 builds them for seconds.
    ///
    /// Red-check: leave the beat out of `PipelineDevice::report`, and the wait
    /// goes on from its start.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_pipeline_a_raster_thread_builds_is_a_beat() {
        const BEFORE: std::time::Duration = std::time::Duration::from_millis(20);
        let pulse = std::sync::Arc::new(crate::pulse::Pulse::default());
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
