//! Pipelines for the separable Gaussian and Dual Kawase blur filter passes.
//!
//! [`BlurPipeline`] pre-compiles all three blur fragment entry points from one
//! shared `ShaderModule` (`crate::shaders::BLUR`) at startup:
//! - `pipeline` (`fs_main`): separable 1D Gaussian H/V pass with full `TileMode`.
//! - `kawase_down_pipeline` (`fs_kawase_down`): 5-tap Dual Kawase 2x downsample.
//! - `kawase_up_pipeline` (`fs_kawase_up`): 8-tap Dual Kawase tent 2x upsample.

use super::generated::blur;

const _GENERATED_BLUR_UNIFORMS_SIZE_CHECK: () = {
    assert!(std::mem::size_of::<blur::BlurUniforms>() == 48);
};

const _GENERATED_BLUR_TEXTURE_SIZE_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, texture_size) == 0);
};

const _GENERATED_BLUR_SIGMA_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, sigma) == 8);
};

const _GENERATED_BLUR_DIRECTION_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, direction) == 12);
};

const _GENERATED_BLUR_CONTENT_RECT_UV_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, content_rect_uv) == 16);
};

const _GENERATED_BLUR_KAWASE_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, kawase_offset) == 32);
};

const _GENERATED_BLUR_TILE_MODE_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, tile_mode) == 40);
};

const _GENERATED_BLUR_PASS_FLAGS_OFFSET_CHECK: () = {
    assert!(std::mem::offset_of!(blur::BlurUniforms, pass_flags) == 44);
};

/// AOT-compiled render pipelines for Gaussian and Dual Kawase blur passes.
#[derive(Clone)]
pub(crate) struct BlurPipeline {
    /// Separable Gaussian H/V render pipeline (`fs_main`).
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// Dual Kawase 5-tap 2x downsample render pipeline (`fs_kawase_down`).
    pub(crate) kawase_down_pipeline: wgpu::RenderPipeline,
    /// Dual Kawase 8-tap 2x upsample render pipeline (`fs_kawase_up`).
    pub(crate) kawase_up_pipeline: wgpu::RenderPipeline,
    /// Cached group-0 bind-group layout reused across blur passes.
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    /// Cached linear `ClampToEdge` sampler reused across blur passes.
    pub(crate) sampler: wgpu::Sampler,
}

impl BlurPipeline {
    /// Build all three blur pipelines for `surface_format` from one `ShaderModule`.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let device = gpu.device();
        let bind_group_layout = blur::WgpuBindGroup0::get_bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Blur Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(crate::shaders::BLUR)),
        });

        let build_variant = |label: &'static str, fs_entry: &'static str| {
            gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs_entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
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
                    count: 1,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: gpu.cache(),
            })
        };

        let pipeline = build_variant("Blur Gaussian Pipeline", "fs_main");
        let kawase_down_pipeline = build_variant("Blur Kawase Down Pipeline", "fs_kawase_down");
        let kawase_up_pipeline = build_variant("Blur Kawase Up Pipeline", "fs_kawase_up");

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Blur Linear Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        Self {
            pipeline,
            kawase_down_pipeline,
            kawase_up_pipeline,
            bind_group_layout,
            sampler,
        }
    }
}
