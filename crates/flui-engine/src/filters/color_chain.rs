//! Fused multi-stage per-pixel colour-filter pass (`ColorMatrix`, `Mode`, `Gamma`).
//!
//! Collapses up to [`MAX_FUSED_COLOR_FILTERS`] consecutive [`LayerFilter`]s into
//! a single fullscreen render pass, eliminating intermediate offscreen targets
//! and redundant full-screen memory bandwidth while preserving exact per-stage
//! `[0, 1]` clamping via the shared `color_filter.wgsl` functions.

use bytemuck::{Pod, Zeroable, bytes_of};

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    record::command_ir::{GammaDirection, LayerFilter},
    resources::uniform_pool::UniformPool,
};

/// Maximum number of [`LayerFilter`] stages fused into one render pass.
pub(crate) const MAX_FUSED_COLOR_FILTERS: usize = 8;

const STAGE_KIND_MATRIX: u32 = 0;
const STAGE_KIND_MODE: u32 = 1;
const STAGE_KIND_GAMMA: u32 = 2;

/// Matches `ImageSourceFilter` in `shaders/color_filter.wgsl` (112 bytes, align 16).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ColorChainStage {
    matrix: [[f32; 4]; 4],
    offset: [f32; 4],
    color: [f32; 4],
    kind: u32,
    mode: u32,
    _pad: [u32; 2],
}

/// Matches `ColorChainUniforms` in `shaders/effects/color_chain.wgsl` (912 bytes).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct ColorChainUniforms {
    count: u32,
    _pad: [u32; 3],
    stages: [ColorChainStage; MAX_FUSED_COLOR_FILTERS],
}

const _COLOR_CHAIN_LAYOUT_CHECK: () = {
    assert!(std::mem::size_of::<ColorChainStage>() == 112);
    assert!(std::mem::offset_of!(ColorChainStage, matrix) == 0);
    assert!(std::mem::offset_of!(ColorChainStage, offset) == 64);
    assert!(std::mem::offset_of!(ColorChainStage, color) == 80);
    assert!(std::mem::offset_of!(ColorChainStage, kind) == 96);
    assert!(std::mem::offset_of!(ColorChainStage, mode) == 100);
    assert!(std::mem::offset_of!(ColorChainStage, _pad) == 104);
    assert!(std::mem::size_of::<ColorChainUniforms>() == 912);
    assert!(std::mem::offset_of!(ColorChainUniforms, count) == 0);
    assert!(std::mem::offset_of!(ColorChainUniforms, stages) == 16);
};

fn encode_stage(filter: LayerFilter) -> ColorChainStage {
    match filter {
        LayerFilter::ColorMatrix(v) => ColorChainStage {
            matrix: [
                [v[0], v[5], v[10], v[15]],
                [v[1], v[6], v[11], v[16]],
                [v[2], v[7], v[12], v[17]],
                [v[3], v[8], v[13], v[18]],
            ],
            offset: [v[4], v[9], v[14], v[19]],
            color: [0.0; 4],
            kind: STAGE_KIND_MATRIX,
            mode: 0,
            _pad: [0; 2],
        },
        LayerFilter::Mode { color, blend_mode } => ColorChainStage {
            matrix: [[0.0; 4]; 4],
            offset: [0.0; 4],
            color,
            kind: STAGE_KIND_MODE,
            mode: crate::shaders::blend_mode_number(blend_mode),
            _pad: [0; 2],
        },
        LayerFilter::Gamma(direction) => ColorChainStage {
            matrix: [[0.0; 4]; 4],
            offset: [0.0; 4],
            color: [0.0; 4],
            kind: STAGE_KIND_GAMMA,
            mode: match direction {
                GammaDirection::SrgbToLinear => 0,
                GammaDirection::LinearToSrgb => 1,
            },
            _pad: [0; 2],
        },
    }
}

/// Number of render passes `layer_chain` / `fold_layer_filter_chain` emits for
/// `filter_count` consecutive [`LayerFilter`]s.
#[inline]
pub(crate) const fn fused_pass_count(filter_count: usize) -> usize {
    if filter_count <= 1 {
        filter_count
    } else {
        filter_count.div_ceil(MAX_FUSED_COLOR_FILTERS)
    }
}

/// Render pipeline for the fused colour-filter chain pass.
#[derive(Clone)]
pub(crate) struct ColorChainPipeline {
    pub(crate) pipeline: wgpu::RenderPipeline,
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) sampler: wgpu::Sampler,
}

impl ColorChainPipeline {
    /// Build the pipeline for `surface_format`.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samplers: &crate::filters::pass::FilterSamplers,
    ) -> Self {
        let bind_group_layout =
            gpu.device()
                .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("Color Chain Bind Group Layout"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: std::num::NonZeroU64::new(std::mem::size_of::<
                                    ColorChainUniforms,
                                >(
                                )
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
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                            count: None,
                        },
                    ],
                });
        let pipeline = crate::filters::pass::create_fullscreen_replace_pipeline(
            gpu,
            crate::filters::pass::FullscreenPipelineSpec {
                label: "Color Chain Pipeline",
                bind_group_layouts: &[Some(&bind_group_layout)],
                wgsl: crate::shaders::COLOR_CHAIN,
                surface_format,
                constants: &[],
            },
        );
        Self {
            pipeline,
            bind_group_layout,
            sampler: samplers.nearest.clone(),
        }
    }
}

/// Apply a slice of `1..=MAX_FUSED_COLOR_FILTERS` [`LayerFilter`]s to `source`
/// in a single fullscreen pass, writing premultiplied RGBA into `target`.
pub(crate) fn apply_color_chain(
    filters: &[LayerFilter],
    source: &wgpu::TextureView,
    target: &PassTarget,
    pipeline: &ColorChainPipeline,
    uniform_pool: &mut UniformPool,
    device: &wgpu::Device,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) {
    debug_assert!(
        !filters.is_empty() && filters.len() <= MAX_FUSED_COLOR_FILTERS,
        "apply_color_chain expects 1..=MAX_FUSED_COLOR_FILTERS stages"
    );
    let mut stages = [ColorChainStage::zeroed(); MAX_FUSED_COLOR_FILTERS];
    for (slot, &filter) in stages.iter_mut().zip(filters) {
        *slot = encode_stage(filter);
    }
    let uniforms = ColorChainUniforms {
        count: filters.len() as u32,
        _pad: [0; 3],
        stages,
    };
    encode_single_source_filter(
        SingleSourceFilterPass {
            label: "Color Filter Chain Pass",
            pipeline: &pipeline.pipeline,
            bind_group_layout: &pipeline.bind_group_layout,
            sampler: &pipeline.sampler,
            uniform_bytes: bytes_of(&uniforms),
            source,
            target,
            timestamp_writes: None,
        },
        uniform_pool,
        device,
        encoder,
    );
}
