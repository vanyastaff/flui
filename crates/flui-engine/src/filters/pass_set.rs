//! The pipelines of a layer's filters and of an advanced blend composite,
//! built as one entry at the head of the deferred warm-up list rather than
//! with the set a first frame waits for (ADR-0456 §3).
//!
//! A frame that draws no filter, backdrop or advanced blend never waits for
//! them; one that draws such a layer before the warm-up hands them over
//! builds them through [`PipelineSet::ensure_filters`](crate::replay::pipeline_set::PipelineSet::ensure_filters), counted
//! as that frame's builds.

use crate::{
    device::pipeline_device::PipelineDevice,
    filters::{
        advanced_blend::AdvancedBlendPipeline, blur::BlurPipeline, color_chain::ColorChainPipeline,
        color_matrix::ColorMatrixPipeline, gamma::GammaPipeline, lut::LutPipeline,
        mode::ModePipeline, morphology::MorphologyPipeline, pass::FilterSamplers,
        resample::ResamplePipeline,
    },
};

/// The filter passes' pipelines of one target format, sharing one pair of
/// samplers.
#[derive(Clone)]
pub(crate) struct PassSet {
    pub(crate) advanced_blend: AdvancedBlendPipeline,
    pub(crate) color_chain: ColorChainPipeline,
    pub(crate) color_matrix: ColorMatrixPipeline,
    pub(crate) morphology: MorphologyPipeline,
    pub(crate) resample: ResamplePipeline,
    pub(crate) mode: ModePipeline,
    pub(crate) gamma: GammaPipeline,
    pub(crate) blur: BlurPipeline,
    pub(crate) lut: LutPipeline,
}

impl PassSet {
    /// Every filter pipeline for `surface_format`, whose advanced blend
    /// composite binds `viewport_layout` at group 0.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let samplers = FilterSamplers::new(gpu.device());
        Self {
            advanced_blend: AdvancedBlendPipeline::new(
                gpu,
                surface_format,
                viewport_layout,
                &samplers,
            ),
            color_chain: ColorChainPipeline::new(gpu, surface_format, &samplers),
            color_matrix: ColorMatrixPipeline::new(gpu, surface_format, &samplers),
            morphology: MorphologyPipeline::new(gpu, surface_format, &samplers),
            resample: ResamplePipeline::new(gpu, surface_format, &samplers),
            mode: ModePipeline::new(gpu, surface_format, &samplers),
            gamma: GammaPipeline::new(gpu, surface_format, &samplers),
            blur: BlurPipeline::new(gpu, surface_format, &samplers),
            lut: LutPipeline::new(gpu, surface_format, &samplers),
        }
    }
}
