//! Shared unit-quad instanced pipeline constructors and Early-Z depth states.
//!
//! Every instanced 2D primitive pipeline (rectangles, circles, arcs, textures,
//! glyphs, gradients, analytical shadows) shares the unit-quad vertex buffer
//! in slot 0 and binds its per-primitive instance layout in slot 1.

use crate::device::{
    pipeline_device::PipelineDevice,
    samples::{PassDepth, Samples},
};

fn instanced_quad_primitive_state() -> wgpu::PrimitiveState {
    wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: None,
        polygon_mode: wgpu::PolygonMode::Fill,
        unclipped_depth: false,
        conservative: false,
    }
}

fn multisample_state(samples: Samples) -> wgpu::MultisampleState {
    wgpu::MultisampleState {
        count: samples.count(),
        mask: !0,
        alpha_to_coverage_enabled: false,
    }
}

/// Depth state for Early-Z pass 1 opaque occluders (`Less`, depth write on).
pub(crate) fn opaque_depth_write() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

/// Depth state for Early-Z pass 2 translucent draws (`LessEqual`, depth write
/// off so translucent batches blend in submission order behind pass-1 occluders).
pub(crate) fn translucent_depth_test() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: wgpu::TextureFormat::Depth32Float,
        depth_write_enabled: Some(false),
        depth_compare: Some(wgpu::CompareFunction::LessEqual),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

/// Vertex buffer layout for the shared unit-quad (`2 * f32` position only).
fn unit_quad_vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &wgpu::vertex_attr_array![0 => Float32x2],
    }
}

/// Parameters distinguishing one unit-quad instanced pipeline from another.
///
/// Labels borrow so per-blend-mode pipelines (`GradientPipelines`) can format
/// mode-specific debug labels on creation.
pub(crate) struct QuadPipelineSpec<'a> {
    pub(crate) shader_label: &'a str,
    pub(crate) pipeline_label: &'a str,
    /// WGSL source with `vs_main`/`fs_main` entry points over the shared
    /// unit-quad vertex layout (slot 0) and one instance buffer (slot 1).
    pub(crate) shader_source: &'static str,
    pub(crate) instance_layout: wgpu::VertexBufferLayout<'static>,
    pub(crate) blend: wgpu::BlendState,
    /// Pipeline-override constants read by the fragment stage.
    pub(crate) constants: &'a [(&'static str, f64)],
}

/// Pre-compiled shader module and specialization parameters for a unit-quad pipeline.
pub(crate) struct ModuleQuadSpec<'a> {
    pub(crate) shader: &'a wgpu::ShaderModule,
    pub(crate) pipeline_label: &'a str,
    pub(crate) vertex_entry: &'static str,
    pub(crate) instance_layout: wgpu::VertexBufferLayout<'static>,
    pub(crate) constants: &'a [(&'static str, f64)],
}

/// Build a unit-quad instanced pipeline writing one color target in
/// `surface_format`, for a pass at `samples` and `depth` (ADR-0454 §1,
/// ADR-0481 §4).
pub(crate) fn create_unit_quad_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(spec.blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    create_unit_quad_pipeline_with_targets(gpu, layout, spec, &targets, "vs_main", samples, depth)
}

/// Build a one-sample unit-quad instanced pipeline with an Early-Z
/// `DepthStencilState`: early-Z admits no four-sample pass (ADR-0454 §1).
pub(crate) fn create_unit_quad_pipeline_with_depth(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
    depth_stencil: wgpu::DepthStencilState,
) -> wgpu::RenderPipeline {
    let shader = gpu
        .device()
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(spec.shader_label),
            source: wgpu::ShaderSource::Wgsl(spec.shader_source.into()),
        });
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(spec.blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.pipeline_label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            buffers: &[
                Some(unit_quad_vertex_buffer_layout()),
                Some(spec.instance_layout.clone()),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            targets: &targets,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: spec.constants,
                ..Default::default()
            },
        }),
        primitive: instanced_quad_primitive_state(),
        depth_stencil: Some(depth_stencil),
        multisample: multisample_state(Samples::One),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn create_unit_quad_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    blend: wgpu::BlendState,
    spec: ModuleQuadSpec<'_>,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    let targets = [Some(wgpu::ColorTargetState {
        format: surface_format,
        blend: Some(blend),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    create_unit_quad_pipeline_with_targets_from_module(gpu, layout, &targets, spec, samples, depth)
}

pub(crate) fn create_unit_quad_pipeline_with_targets_from_module(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    targets: &[Option<wgpu::ColorTargetState>],
    spec: ModuleQuadSpec<'_>,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(spec.pipeline_label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: spec.shader,
            entry_point: Some(spec.vertex_entry),
            buffers: &[
                Some(unit_quad_vertex_buffer_layout()),
                Some(spec.instance_layout),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: spec.shader,
            entry_point: Some("fs_main"),
            targets,
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: spec.constants,
                ..Default::default()
            },
        }),
        primitive: instanced_quad_primitive_state(),
        depth_stencil: depth.state(),
        multisample: multisample_state(samples),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn create_unit_quad_pipeline_with_targets(
    gpu: PipelineDevice<'_>,
    layout: &wgpu::PipelineLayout,
    spec: &QuadPipelineSpec<'_>,
    targets: &[Option<wgpu::ColorTargetState>],
    vertex_entry: &'static str,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    let shader = gpu
        .device()
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(spec.shader_label),
            source: wgpu::ShaderSource::Wgsl(spec.shader_source.into()),
        });
    create_unit_quad_pipeline_with_targets_from_module(
        gpu,
        layout,
        targets,
        ModuleQuadSpec {
            shader: &shader,
            pipeline_label: spec.pipeline_label,
            vertex_entry,
            instance_layout: spec.instance_layout.clone(),
            constants: spec.constants,
        },
        samples,
        depth,
    )
}
