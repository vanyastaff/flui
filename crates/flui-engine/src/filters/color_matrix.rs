//! The pass that runs a matrix of colours over each texel, for a step of a filter chain that no quad applies.

use bytemuck::{Pod, Zeroable, bytes_of};
use flui_painting::paint::ColorMatrix;

use crate::{
    device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout},
    filters::sheet::{Between, StepDraw},
    record::image_source::columns_of,
    resources::uniform_pool::UniformPool,
};

/// Matches `ColorMatrixUniforms` in `shaders/effects/color_matrix.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ColorMatrixUniforms {
    matrix: [[f32; 4]; 4],
    offset: [f32; 4],
    shift: [i32; 2],
    _pad: [u32; 2],
}

const _COLOR_MATRIX_LAYOUT_CHECK: () = {
    assert!(std::mem::size_of::<ColorMatrixUniforms>() == 96);
    assert!(std::mem::offset_of!(ColorMatrixUniforms, offset) == 64);
    assert!(std::mem::offset_of!(ColorMatrixUniforms, shift) == 80);
};

/// Render pipeline of the pass.
#[derive(Clone)]
pub(crate) struct ColorMatrixPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: GroupLayout,
}

impl ColorMatrixPipeline {
    /// Build the pipeline for `surface_format`.
    pub(crate) fn new(gpu: PipelineDevice<'_>, surface_format: wgpu::TextureFormat) -> Self {
        let layout = gpu.bind_group_layout(
            "Color Matrix Bind Group Layout",
            &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                            ColorMatrixUniforms,
                        >()
                            as u64),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        );
        let pipeline = crate::filters::pass::create_fullscreen_replace_pipeline(
            gpu,
            crate::filters::pass::FullscreenPipelineSpec {
                label: "Color Matrix Pipeline",
                bind_group_layouts: &[Some(&layout)],
                shader: crate::shaders::COLOR_MATRIX,
                surface_format,
                constants: &[],
            },
        );
        Self { pipeline, layout }
    }
}

/// The pass that runs `matrix` over each texel of a premultiplied texture, where its textures are shared
/// `between` tiles.
pub(super) fn draw<'a>(
    matrix: &ColorMatrix,
    between: Option<Between>,
    pipeline: &'a ColorMatrixPipeline,
    uniform_pool: &mut UniformPool,
) -> StepDraw<'a> {
    let (matrix, offset) = columns_of(matrix);
    let uniforms = ColorMatrixUniforms {
        matrix,
        offset,
        shift: between.map_or([0; 2], Between::shift),
        _pad: [0; 2],
    };
    StepDraw {
        label: "Color Matrix Pass",
        pipeline: &pipeline.pipeline,
        layout: &pipeline.layout,
        uniforms: uniform_pool.alloc(bytes_of(&uniforms)),
        sampler: None,
        lookup: None,
    }
}
