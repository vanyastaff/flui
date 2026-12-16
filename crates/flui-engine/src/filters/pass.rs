//! Shared pipeline builders, clamped samplers, and single-source pass encoding
//! for vertex-less fullscreen `BlendState::REPLACE` filter passes.

use std::borrow::Cow;

use crate::{
    frame::encoder::FrameEncoder, graph::PassTarget, pipelines::PipelineDevice,
    resources::uniform_pool::UniformPool,
};

/// Shared `ClampToEdge` nearest and bilinear samplers reused across all
/// fullscreen filter pipelines in a [`crate::pipelines::set::PipelineSet`].
///
/// Cloning a `wgpu::Sampler` increments an internal reference count without
/// allocating a new driver sampler object, so sharing one pair per pipeline set
/// replaces ten identical `create_sampler` calls with two.
#[derive(Clone, Debug)]
pub(crate) struct FilterSamplers {
    pub(crate) nearest: wgpu::Sampler,
    pub(crate) linear: wgpu::Sampler,
}

impl FilterSamplers {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let make = |label: &'static str, filter: wgpu::FilterMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            })
        };
        Self {
            nearest: make("FLUI Filter Nearest Sampler", wgpu::FilterMode::Nearest),
            linear: make("FLUI Filter Linear Sampler", wgpu::FilterMode::Linear),
        }
    }
}

/// Inputs for compiling a single-entry vertex-less fullscreen replace pipeline.
#[derive(Clone, Copy)]
pub(crate) struct FullscreenPipelineSpec<'a> {
    pub(crate) label: &'static str,
    pub(crate) bind_group_layouts: &'a [Option<&'a wgpu::BindGroupLayout>],
    pub(crate) wgsl: &'static str,
    pub(crate) surface_format: wgpu::TextureFormat,
    pub(crate) constants: &'a [(&'a str, f64)],
}

/// Compile a vertex-less fullscreen `BlendState::REPLACE` pipeline (`vs_main` ->
/// `fs_entry`) from an already-created `PipelineLayout` and `ShaderModule` at
/// one sample.
pub(crate) fn create_fullscreen_replace_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    label: &'static str,
    fs_entry: &'static str,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    create_fullscreen_replace_pipeline_from_module_with_samples(
        gpu,
        layout,
        shader,
        surface_format,
        label,
        fs_entry,
        constants,
        crate::pipelines::variants::Samples::One,
    )
}

/// Compile a vertex-less fullscreen `BlendState::REPLACE` pipeline (`vs_main` ->
/// `fs_entry`) at `samples`.
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors RenderPipelineDescriptor fields"
)]
fn create_fullscreen_replace_pipeline_from_module_with_samples(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    label: &'static str,
    fs_entry: &'static str,
    constants: &[(&str, f64)],
    samples: crate::pipelines::variants::Samples,
) -> wgpu::RenderPipeline {
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: samples.count(),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    })
}

/// Create the `PipelineLayout` and `ShaderModule` for `spec` and compile its
/// `vs_main` -> `fs_main` fullscreen `BlendState::REPLACE` render pipeline at
/// one sample.
pub(crate) fn create_fullscreen_replace_pipeline(
    gpu: PipelineDevice<'_>,
    spec: FullscreenPipelineSpec<'_>,
) -> wgpu::RenderPipeline {
    create_fullscreen_replace_pipeline_with_samples(
        gpu,
        spec,
        crate::pipelines::variants::Samples::One,
    )
}

/// Create the `PipelineLayout` and `ShaderModule` for `spec` and compile its
/// `vs_main` -> `fs_main` fullscreen `BlendState::REPLACE` render pipeline at
/// `samples`.
pub(crate) fn create_fullscreen_replace_pipeline_with_samples(
    gpu: PipelineDevice<'_>,
    spec: FullscreenPipelineSpec<'_>,
    samples: crate::pipelines::variants::Samples,
) -> wgpu::RenderPipeline {
    let device = gpu.device();
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(spec.label),
        bind_group_layouts: spec.bind_group_layouts,
        immediate_size: 0,
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(spec.label),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(spec.wgsl)),
    });
    create_fullscreen_replace_pipeline_from_module_with_samples(
        gpu,
        &pipeline_layout,
        &shader,
        spec.surface_format,
        spec.label,
        "fs_main",
        spec.constants,
        samples,
    )
}

/// Inputs for encoding a vertex-less fullscreen filter pass with the canonical
/// 3-binding group-0 layout (`0`: uniform block, `1`: source 2D texture view,
/// `2`: sampler).
pub(crate) struct SingleSourceFilterPass<'a> {
    pub(crate) label: &'static str,
    pub(crate) pipeline: &'a wgpu::RenderPipeline,
    pub(crate) bind_group_layout: &'a wgpu::BindGroupLayout,
    pub(crate) sampler: &'a wgpu::Sampler,
    pub(crate) uniform_bytes: &'a [u8],
    pub(crate) source: &'a wgpu::TextureView,
    pub(crate) target: &'a PassTarget,
    pub(crate) timestamp_writes: Option<wgpu::RenderPassTimestampWrites<'a>>,
}

/// Allocate `pass.uniform_bytes` from `uniform_pool`, bind group 0, and encode a
/// 3-vertex fullscreen replace render pass into `encoder`.
pub(crate) fn encode_single_source_filter(
    pass: SingleSourceFilterPass<'_>,
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut FrameEncoder,
) {
    let uniform_slice = uniform_pool.alloc(pass.uniform_bytes);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(pass.label),
        layout: pass.bind_group_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_slice.as_binding_resource(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(pass.source),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(pass.sampler),
            },
        ],
    });
    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(pass.label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &pass.target.view,
            resolve_target: None,
            depth_slice: None,
            ops: pass.target.ops,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: pass.timestamp_writes,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    render_pass.set_pipeline(pass.pipeline);
    render_pass.set_bind_group(0, &bind_group, &[]);
    render_pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "testing")]
    #[test]
    fn pipeline_set_shares_clamped_filter_samplers() {
        use crate::pipelines::{PipelineDevice, set::PipelineSet};

        let device = crate::tests::support::noop_device();
        let pipelines = PipelineSet::new(
            PipelineDevice::uncached(&device),
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );

        let nearest = &pipelines.color_matrix.sampler;
        assert_eq!(nearest, &pipelines.mode.sampler);
        assert_eq!(nearest, &pipelines.gamma.sampler);
        assert_eq!(nearest, &pipelines.morphology.sampler);
        assert_eq!(nearest, &pipelines.resample.nearest_sampler);
        assert_eq!(nearest, &pipelines.advanced_blend.nearest_sampler);

        let linear = &pipelines.blur.sampler;
        assert_eq!(linear, &pipelines.lut.sampler);
        assert_eq!(linear, &pipelines.resample.linear_sampler);
        assert_eq!(linear, &pipelines.advanced_blend.linear_sampler);
        assert_ne!(nearest, linear);
    }

    #[test]
    fn fullscreen_effect_shaders_synthesize_three_vertex_triangle() {
        use crate::shaders;

        let fullscreen = [
            ("BLIT", shaders::BLIT),
            ("PRESENT_TRANSFORM", shaders::PRESENT_TRANSFORM),
            ("MIPMAP_DOWNSAMPLE", shaders::MIPMAP_DOWNSAMPLE),
            ("BLUR", shaders::BLUR),
            ("COLOR_MATRIX", shaders::COLOR_MATRIX),
            ("GAMMA", shaders::GAMMA),
            ("LUT_1D", shaders::LUT_1D),
            ("LUT_3D", shaders::LUT_3D),
            ("MODE", shaders::MODE),
            ("MORPHOLOGY", shaders::MORPHOLOGY),
            ("RESAMPLE", shaders::RESAMPLE),
        ];
        for (name, wgsl) in fullscreen {
            assert!(
                wgsl.contains("@builtin(vertex_index)"),
                "{name} must synthesize fullscreen vertices from @builtin(vertex_index)"
            );
            assert!(
                !wgsl.contains(", 6>") && !wgsl.contains(",6>"),
                "{name} must not retain a 6-vertex quad lookup array"
            );
        }
        for (name, wgsl) in [
            ("LUT_1D", shaders::LUT_1D),
            ("LUT_3D", shaders::LUT_3D),
            ("RESAMPLE", shaders::RESAMPLE),
        ] {
            assert_eq!(
                wgsl.matches("@location(").count(),
                1,
                "{name} reads pixel position directly and must emit only the fragment @location(0) target"
            );
        }
    }
}
