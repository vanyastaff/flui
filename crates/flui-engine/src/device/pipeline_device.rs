//! The one seam through which layouts, shaders and render pipelines are created
//! (ADR-0513 §1, ADR-0456 §5, ADR-0458 §3 M7).

use std::cell::Cell;
#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
use std::sync::Arc;

#[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
use crate::device::{
    bytecode::{Bytecode, LeftToWgpu, Stages},
    frame_errors,
};
use crate::{
    device::{
        built_once::ObjectOrigin,
        pipeline_descriptor::{PipelineDescriptor, Stage},
        pipeline_table::{GroupLayout, PipelineLayout, PipelineTable},
        shader::Shader,
    },
    shaders::ShaderText,
};

/// The compiled code of a device's pipelines that is kept from one run to the next. A clone
/// names the same.
#[derive(Clone, Debug)]
pub(crate) enum KeptCode {
    /// The driver keeps it, on Vulkan.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "a browser keeps the code of its pipelines itself")
    )]
    Driver(wgpu::PipelineCache),
    /// The engine keeps it, on Direct3D 12.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    Bytecode(Bytecode),
}

/// What the pipelines of one device are created from: the code kept of them, where any is, and
/// the table of what the device has already.
///
/// A clone names the same code and the same table, so a structure that creates pipelines
/// on first use keeps one until then. The default keeps no code and has an empty table.
#[derive(Clone, Debug, Default)]
pub(crate) struct PipelineSource {
    kept: Option<KeptCode>,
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
    pub(crate) fn new(kept: Option<KeptCode>, table: &PipelineTable) -> Self {
        Self {
            kept,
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

    /// Lets go of what naga read of the engine's own shaders, and of the bytecode inflated of them,
    /// which nothing asks for between two
    /// pipelines that are not there yet.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn forget_parsed(&self) {
        for shader in self.table.shaders().asked_for() {
            shader.forget_parsed();
        }
        if let Some(KeptCode::Bytecode(bytecode)) = &self.kept {
            bytecode.forget_inflated();
        }
    }

    /// What the device has of layouts, shaders and pipelines.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn table(&self) -> &PipelineTable {
        &self.table
    }
}

/// One pipeline asked of a device, from the first look for it to what is said of it once it is
/// there: [`PipelineDevice::request`] and [`Self::answered`].
pub(crate) struct PipelineRequest<'a> {
    gpu: PipelineDevice<'a>,
    label: &'a str,
    started: web_time::Instant,
    /// Why wgpu compiled the pipeline, where the engine keeps the bytecode of its shaders.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    left_to_wgpu: Cell<Option<LeftToWgpu>>,
}

/// The modules of a pipeline's stages.
pub(super) struct Modules {
    pub(super) vertex: wgpu::ShaderModule,
    pub(super) fragment: Option<wgpu::ShaderModule>,
}

/// A device, what its pipelines are created from, and where a pipeline a frame
/// had to wait for is counted: [`PipelineSource::ahead`] and
/// [`PipelineSource::on_frame`].
///
/// Every layout, shader and pipeline of the engine is asked for here, so none
/// is created twice on a device, and none outside what is kept between runs or the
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

    /// The shader of `text`, one of the engine's own: the same one whichever pipeline of the
    /// device asks, called `label` by the first. It is compiled with the first pipeline created
    /// from it.
    pub(crate) fn shader(self, label: &str, text: ShaderText) -> Shader {
        self.source.table.shaders().shader(label, text)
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

    /// The layout of a pipeline that binds `groups`, called `label` by the first pipeline of the
    /// device that asks for one of these groups. It is made with the first pipeline over it.
    pub(crate) fn pipeline_layout(
        self,
        label: &str,
        groups: &[Option<&GroupLayout>],
    ) -> PipelineLayout {
        self.source.table.pipeline_layout(label, groups)
    }

    /// The pipeline `descriptor` describes over `layout`: the one the device
    /// has, or a new one created with what is kept between runs. Where another
    /// thread is creating it, this one waits for that.
    pub(crate) fn render_pipeline(
        self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let request = self.request(descriptor.label);
        let (pipeline, object_origin) =
            self.source.table.render_pipeline(layout, descriptor, || {
                #[cfg(all(test, feature = "testing"))]
                self.source
                    .table
                    .watch
                    .on_build_started(self.device, descriptor.label);
                request.create(layout, descriptor)
            });
        request.answered(object_origin);
        pipeline
    }

    /// A pipeline called `label` for a table of its own (`ProgramTable`) or for a cache that lets
    /// it go again: an application's program.
    pub(crate) fn request<'l>(self, label: &'l str) -> PipelineRequest<'l>
    where
        'a: 'l,
    {
        PipelineRequest {
            gpu: self,
            label,
            started: web_time::Instant::now(),
            #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
            left_to_wgpu: Cell::new(None),
        }
    }

    /// Creates the pipeline from the text of its shaders, which wgpu compiles.
    fn create_from_text(
        self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let module_of = |stage: Stage<'_>| {
            let made = stage.shader.module(self.device);
            #[cfg(all(test, feature = "testing"))]
            if made.1 == ObjectOrigin::Built {
                self.source.table.watch.compiled(&stage.shader.wgsl());
            }
            made.0
        };
        let modules = Modules {
            vertex: module_of(descriptor.vertex),
            fragment: descriptor.fragment.map(|(stage, _)| module_of(stage)),
        };
        self.create_from(
            &modules,
            &self.source.table.made(layout, self.device),
            descriptor,
        )
    }

    /// Creates the pipeline from `stages`, or answers with what the device refuses in it.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    fn create_from_bytecode(
        self,
        stages: &Stages,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> Result<wgpu::RenderPipeline, wgpu::Error> {
        // Its error is no fault of the bytecode, so the scopes do not hear it.
        let layout = self.source.table.made(layout, self.device);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let modules = stages.modules(self.device, descriptor);
        let pipeline = self.create_from(&modules, &layout, descriptor);
        // wgpu's own devices answer at once.
        let refused = [
            pollster::block_on(validation.pop()),
            pollster::block_on(internal.pop()),
        ];
        refused
            .into_iter()
            .flatten()
            .next()
            .map_or(Ok(pipeline), Err)
    }

    /// Creates the pipeline of `modules`, which are `descriptor`'s shaders.
    fn create_from(
        self,
        modules: &Modules,
        layout: &wgpu::PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let fragment = descriptor.fragment.zip(modules.fragment.as_ref());
        let cache = match &self.source.kept {
            Some(KeptCode::Driver(cache)) => Some(cache),
            _ => None,
        };
        let descriptor = wgpu::RenderPipelineDescriptor {
            label: Some(descriptor.label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: &modules.vertex,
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
            cache,
        };
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0456 §5: the one site that creates a render pipeline"
        )]
        self.device.create_render_pipeline(&descriptor)
    }
}

impl PipelineRequest<'_> {
    /// Creates the pipeline `descriptor` describes over `layout`.
    ///
    /// Its targets blend alike and write the same channels, on every backend:
    /// GLES 3.0 and WebGL2 have one blend state for all of a pass's targets
    /// (`DownlevelFlags::INDEPENDENT_BLEND`), and a device that has more would
    /// hide the pipeline they refuse. A debug build holds it.
    pub(crate) fn create(
        &self,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        debug_assert!(
            targets_blend_alike(descriptor),
            "BUG: the targets of {:?} blend apart, which GLES 3.0 and WebGL2 refuse",
            descriptor.label,
        );
        #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
        if let Some(KeptCode::Bytecode(bytecode)) = &self.gpu.source.kept {
            return self.create_keeping(bytecode, layout, descriptor);
        }
        self.gpu.create_from_text(layout, descriptor)
    }

    /// Creates the pipeline from the bytecode of its stages, or from their text where a stage has
    /// none or the device refuses it.
    ///
    /// The bytecode is at fault where the device then takes the text, and is not used again. A
    /// device that says of the text too what is wrong is out of memory or asked for what it
    /// cannot do: the bytecode stays. One lost between the two says nothing, and the bytecode is
    /// compiled once more for it.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    fn create_keeping(
        &self,
        bytecode: &Bytecode,
        layout: &PipelineLayout,
        descriptor: &PipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let gpu = self.gpu;
        let why = match bytecode.stages(&layout.groups(), descriptor) {
            Err(why) => {
                #[cfg(all(test, feature = "testing"))]
                if matches!(why, LeftToWgpu::NotWritten(_)) {
                    gpu.source.table.watch.record_missing_hlsl(descriptor.label);
                }
                why
            }
            Ok(stages) => match gpu.create_from_bytecode(&stages, layout, descriptor) {
                Ok(pipeline) => return pipeline,
                Err(error) => {
                    let raised = frame_errors::raised_on_this_thread();
                    let pipeline = gpu.create_from_text(layout, descriptor);
                    if frame_errors::raised_on_this_thread() == raised {
                        let reason: Arc<str> = error.to_string().into();
                        bytecode.refuse(&stages, &reason);
                        self.left_to_wgpu.set(Some(LeftToWgpu::Refused(reason)));
                    }
                    return pipeline;
                }
            },
        };
        self.left_to_wgpu.set(Some(why));
        gpu.create_from_text(layout, descriptor)
    }

    /// Counts a pipeline that was not ready for a frame, and says how long the
    /// frame, or the warm-up, took to have it, and why, where wgpu compiled what the engine
    /// keeps. It runs once the pipeline is there and its place is let go: a subscriber is an
    /// application's code. A create that unwinds (wgpu's error handler) is not counted.
    pub(crate) fn answered(self, object_origin: ObjectOrigin) {
        if object_origin == ObjectOrigin::Ready {
            return;
        }
        let Self { gpu, label, .. } = self;
        if let Some(demanded) = gpu.demanded {
            demanded.add_one();
        }
        // A frame may build dozens, each in a moment, and take seconds.
        crate::pulse::beat();
        #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
        if let Some(why) = self.left_to_wgpu.take() {
            tracing::warn!(%why, label, "wgpu compiled the shaders of a pipeline");
        }
        tracing::debug!(
            label,
            counted = gpu.demanded.is_some(),
            awaited = object_origin == ObjectOrigin::Awaited,
            took = ?self.started.elapsed(),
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
    use std::sync::Arc;

    use super::{
        Bytecode, KeptCode, PipelineDescriptor, PipelineSource, PipelineTable, ShaderText, Stage,
    };
    use crate::{
        device::{bytecode::Compiler, domain::DeviceDomain},
        tests::support,
    };

    /// Builds a pipeline over two targets that blend by `blends`.
    fn build_over_two_targets(blends: [wgpu::BlendState; 2]) {
        let (device, _queue) = support::noop_device_and_queue();
        let source = PipelineSource::default();
        let gpu = source.ahead(&device);
        let shader = gpu.shader(
            "two targets",
            ShaderText::Piece(
                "struct Out { @location(0) a: vec4<f32>, @location(1) b: vec4<f32> }
                @vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }
                @fragment fn fs() -> Out { return Out(vec4<f32>(1.0), vec4<f32>(1.0)); }",
            ),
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

    /// Bytecode the device refuses goes, unless the device refuses the text as well: then the
    /// pipeline or the device is at fault, and the next launch still has the bytecode. The
    /// device here takes no bytecode at all, and no pipeline of three samples.
    ///
    /// Red-check: call `Bytecode::refuse` whatever the text came to, and nothing
    /// is left to save after the pipeline of three samples.
    /// ```diff
    /// src/device/pipeline_device.rs
    /// -                    if frame_errors::raised_on_this_thread() == raised {
    /// +                    if frame_errors::raised_on_this_thread() == raised || true {
    /// ```
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn bytecode_is_at_fault_only_where_the_device_takes_the_text() {
        let (device, queue) =
            support::noop_device_and_queue_with(wgpu::Features::PASSTHROUGH_SHADERS);
        let domain = DeviceDomain::new(Arc::clone(&device), queue);
        for (samples, at_fault) in [(3, false), (1, true)] {
            let bytecode = Bytecode::empty(Compiler::of_system().expect("a test has one"));
            let source = keeping(&bytecode);
            build_of_samples(source.ahead(&device), samples);
            let raised = domain.frame_errors().take_log();
            assert_eq!(raised.is_empty(), at_fault, "{samples} samples: {raised:?}");
            let saved = bytecode.unsaved_payload().expect("the stage was compiled");
            assert_eq!(saved.is_empty(), at_fault, "{samples} samples");
        }
    }

    /// A layout the device refuses is not held, and leaves the table no entry: on the way of the
    /// bytecode too, whose error scopes would hear of it alone. The device here takes no layout
    /// of five groups.
    ///
    /// Red-check: make the layout after the scopes are pushed in
    /// `PipelineDevice::create_from_bytecode`, and it is held though it is no
    /// layout.
    /// ```diff
    /// src/device/pipeline_device.rs
    /// -        let layout = self.source.table.made(layout, self.device);
    ///          let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
    ///          let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
    /// +        let layout = self.source.table.made(layout, self.device);
    /// ```
    ///
    /// Red-check: leave `let_go` out of `PipelineTable::made`, and its entry
    /// stays.
    /// ```diff
    /// src/device/pipeline_table.rs
    /// -        if refused {
    /// +        if refused && false {
    /// ```
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_layout_the_device_refuses_is_not_held() {
        let (device, queue) =
            support::noop_device_and_queue_with(wgpu::Features::PASSTHROUGH_SHADERS);
        let domain = DeviceDomain::new(Arc::clone(&device), queue);
        let source = keeping(&Bytecode::empty(
            Compiler::of_system().expect("a test has one"),
        ));
        let gpu = source.ahead(&device);
        let group = gpu.bind_group_layout("none", &[]);
        // The refused one first: the device refuses the bytecode of the shader as well, and the
        // next pipeline of it takes the text at once.
        for (groups, made) in [(5, 0), (4, 1)] {
            build_over(gpu, &vec![Some(&group); groups], 1);
            let refused = !domain.frame_errors().take_log().is_empty();
            assert_eq!(refused, groups == 5);
            assert_eq!(source.table().layouts_made(), made, "{groups} groups");
            assert_eq!(source.table().layouts(), made, "{groups} groups");
        }
    }

    /// Why a pipeline was left to wgpu is logged once the table has the pipeline: a subscriber
    /// that panics costs the event alone.
    ///
    /// Red-check: log why in `PipelineRequest::create_keeping` and the table has
    /// no pipeline.
    /// ```diff
    /// src/device/pipeline_device.rs
    /// +        tracing::warn!(label = self.label, "wgpu may compile the shaders of a pipeline");
    ///          let why = match bytecode.stages(&layout.groups(), descriptor) {
    /// ```
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_subscriber_hears_of_a_pipeline_the_table_has() {
        let (device, _queue) =
            support::noop_device_and_queue_with(wgpu::Features::PASSTHROUGH_SHADERS);
        let source = keeping(&Bytecode::empty(
            Compiler::of_system().expect("a test has one"),
        ));
        let heard = tracing::subscriber::with_default(support::PanickingSubscriber, || {
            flui_foundation::panic::catch(|| {
                build_of_samples(source.ahead(&device), 1);
            })
        });
        assert!(heard.is_err(), "the subscriber heard of it");
        assert_eq!(source.table().pipelines(), 1);
    }

    /// A source whose device keeps `bytecode` and has nothing yet.
    #[cfg(not(target_arch = "wasm32"))]
    fn keeping(bytecode: &Bytecode) -> PipelineSource {
        PipelineSource::new(
            Some(KeptCode::Bytecode(bytecode.clone())),
            &PipelineTable::default(),
        )
    }

    /// Asks for a pipeline of `samples` samples.
    #[cfg(not(target_arch = "wasm32"))]
    fn build_of_samples(gpu: super::PipelineDevice<'_>, samples: u32) {
        build_over(gpu, &[], samples);
    }

    /// Asks for a pipeline of `samples` samples that binds `groups`.
    #[cfg(not(target_arch = "wasm32"))]
    fn build_over(
        gpu: super::PipelineDevice<'_>,
        groups: &[Option<&super::GroupLayout>],
        samples: u32,
    ) {
        let shader = gpu.shader(
            "samples",
            ShaderText::Piece(
                "@vertex fn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }",
            ),
        );
        let _pipeline = gpu.render_pipeline(
            &gpu.pipeline_layout("samples", groups),
            &PipelineDescriptor {
                label: "samples",
                vertex: Stage::new(&shader, "vs"),
                buffers: &[],
                fragment: None,
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth16Unorm,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
            },
        );
    }

    /// Each pipeline a raster thread builds shows its owner that it gets on: a
    /// first frame on Direct3D 12 builds them for seconds.
    ///
    /// Red-check: leave the beat out of `PipelineRequest::answered`, and the wait
    /// goes on from its start.
    /// ```diff
    /// src/device/pipeline_device.rs
    /// -        crate::pulse::beat();
    /// ```
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_pipeline_a_raster_thread_builds_is_a_beat() {
        const BEFORE: std::time::Duration = std::time::Duration::from_millis(20);
        let pulse = Arc::new(crate::pulse::Pulse::default());
        let asked = web_time::Instant::now();
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a pulse is read by the machine's clock, so the wait takes real time"
        )]
        std::thread::sleep(BEFORE);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                pulse.bind_to_this_thread();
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
