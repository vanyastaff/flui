//! Shared constructors of the instanced pipelines that draw a quad or a box, and Early-Z depth
//! states.
//!
//! Every instanced 2D primitive pipeline (rectangles, circles, arcs, textures, glyphs, gradients,
//! analytical shadows) reads corners from the vertex buffer in slot 0 and its per-primitive
//! instance layout in slot 1. A draw chooses by its indices between the unit square and the two
//! parts of a box (`replay/quad.rs`).

use crate::device::{
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::PipelineDevice,
    pipeline_table::PipelineLayout,
    samples::Samples,
};
use crate::shaders::ShaderText;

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

/// The depth an early-Z pass tests against.
pub(crate) const EARLY_Z_DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Depth state for Early-Z pass 1 opaque occluders (`Less`, depth write on).
pub(crate) fn opaque_depth_write() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: EARLY_Z_DEPTH,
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
        format: EARLY_Z_DEPTH,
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
    /// WGSL source with `vertex_entry` and `fragment_entry` over the shared
    /// corner layout (slot 0) and one instance buffer (slot 1).
    pub(crate) shader_source: ShaderText,
    pub(crate) vertex_entry: &'static str,
    pub(crate) fragment_entry: &'static str,
    pub(crate) instance_layout: wgpu::VertexBufferLayout<'static>,
    /// Pipeline-override constants read by the fragment stage.
    pub(crate) constants: &'a [(&'static str, f64)],
}

/// The one colour target of a pipeline that draws `format` under `blend`.
pub(crate) fn blended_target(
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
) -> [Option<wgpu::ColorTargetState>; 1] {
    [Some(wgpu::ColorTargetState {
        format,
        blend: Some(blend),
        write_mask: wgpu::ColorWrites::ALL,
    })]
}

/// Builds the unit-quad instanced pipeline `spec` describes, writing
/// `targets`, for a pass at `samples` with the depth attachment
/// `depth_stencil` states: a stroke-depth pass's (`PassDepth::state`) or
/// early-Z's, which takes one sample only (ADR-0454 §1, ADR-0481 §4).
pub(crate) fn create_unit_quad_pipeline(
    gpu: PipelineDevice<'_>,
    layout: &PipelineLayout,
    targets: &[Option<wgpu::ColorTargetState>],
    spec: QuadPipelineSpec<'_>,
    samples: Samples,
    depth_stencil: Option<wgpu::DepthStencilState>,
) -> wgpu::RenderPipeline {
    let shader = gpu.shader(spec.shader_label, spec.shader_source);
    gpu.render_pipeline(
        layout,
        &PipelineDescriptor {
            label: spec.pipeline_label,
            vertex: Stage::new(&shader, spec.vertex_entry),
            buffers: &[
                Some(unit_quad_vertex_buffer_layout()),
                Some(spec.instance_layout),
            ],
            fragment: Some((
                Stage::new(&shader, spec.fragment_entry).with_constants(spec.constants),
                targets,
            )),
            primitive: instanced_quad_primitive_state(),
            depth_stencil,
            multisample: multisample_state(samples),
        },
    )
}
