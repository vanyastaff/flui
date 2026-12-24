//! The pipelines of a layer's filters and of an advanced blend composite.
//!
//! A frame waits for those of the filters it draws and for no other: each is found the first
//! time a frame, or the warm-up, asks for it (ADR-0513 §2).

use std::cell::OnceCell;

use crate::{
    device::{pipeline_device::PipelineDevice, pipeline_table::GroupLayout},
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
    surface_format: wgpu::TextureFormat,
    /// Group 0 of the advanced blend composite.
    viewport_layout: GroupLayout,
    samplers: FilterSamplers,
    advanced_blend: OnceCell<AdvancedBlendPipeline>,
    color_chain: OnceCell<ColorChainPipeline>,
    color_matrix: OnceCell<ColorMatrixPipeline>,
    morphology: OnceCell<MorphologyPipeline>,
    resample: OnceCell<ResamplePipeline>,
    mode: OnceCell<ModePipeline>,
    gamma: OnceCell<GammaPipeline>,
    blur: OnceCell<BlurPipeline>,
    lut: OnceCell<LutPipeline>,
}

/// One filter's pipelines, as the warm-up asks for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FilterKind {
    AdvancedBlend,
    Blur,
    ColorChain,
    ColorMatrix,
    Gamma,
    Lut,
    Mode,
    Morphology,
    Resample,
}

impl FilterKind {
    /// Every filter, the likeliest to be drawn first.
    pub(crate) const ALL: [Self; 9] = [
        Self::Blur,
        Self::ColorMatrix,
        Self::AdvancedBlend,
        Self::Resample,
        Self::ColorChain,
        Self::Mode,
        Self::Gamma,
        Self::Morphology,
        Self::Lut,
    ];
}

impl PassSet {
    /// The set for `surface_format`, with no pipeline yet, whose advanced
    /// blend composite binds `viewport_layout` at group 0.
    pub(crate) fn new(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        viewport_layout: GroupLayout,
    ) -> Self {
        Self {
            surface_format,
            viewport_layout,
            samplers: FilterSamplers::new(device),
            advanced_blend: OnceCell::new(),
            color_chain: OnceCell::new(),
            color_matrix: OnceCell::new(),
            morphology: OnceCell::new(),
            resample: OnceCell::new(),
            mode: OnceCell::new(),
            gamma: OnceCell::new(),
            blur: OnceCell::new(),
            lut: OnceCell::new(),
        }
    }

    /// The set, finding through `gpu` what it does not have yet.
    pub(crate) fn on<'a>(&'a self, gpu: PipelineDevice<'a>) -> Filters<'a> {
        Filters { gpu, set: self }
    }
}

/// A [`PassSet`] and the device its pipelines are found on.
#[derive(Clone, Copy)]
pub(crate) struct Filters<'a> {
    gpu: PipelineDevice<'a>,
    set: &'a PassSet,
}

impl<'a> Filters<'a> {
    pub(crate) fn advanced_blend(self) -> &'a AdvancedBlendPipeline {
        let Self { gpu, set } = self;
        set.advanced_blend.get_or_init(|| {
            AdvancedBlendPipeline::new(gpu, set.surface_format, &set.viewport_layout, &set.samplers)
        })
    }

    pub(crate) fn color_chain(self) -> &'a ColorChainPipeline {
        let Self { gpu, set } = self;
        set.color_chain
            .get_or_init(|| ColorChainPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn color_matrix(self) -> &'a ColorMatrixPipeline {
        let Self { gpu, set } = self;
        set.color_matrix
            .get_or_init(|| ColorMatrixPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn morphology(self) -> &'a MorphologyPipeline {
        let Self { gpu, set } = self;
        set.morphology
            .get_or_init(|| MorphologyPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn resample(self) -> &'a ResamplePipeline {
        let Self { gpu, set } = self;
        set.resample
            .get_or_init(|| ResamplePipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn mode(self) -> &'a ModePipeline {
        let Self { gpu, set } = self;
        set.mode
            .get_or_init(|| ModePipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn gamma(self) -> &'a GammaPipeline {
        let Self { gpu, set } = self;
        set.gamma
            .get_or_init(|| GammaPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn blur(self) -> &'a BlurPipeline {
        let Self { gpu, set } = self;
        set.blur
            .get_or_init(|| BlurPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    pub(crate) fn lut(self) -> &'a LutPipeline {
        let Self { gpu, set } = self;
        set.lut
            .get_or_init(|| LutPipeline::new(gpu, set.surface_format, &set.samplers))
    }

    /// Finds the pipelines of `kind`, as the frame that draws it first would.
    pub(crate) fn find(self, kind: FilterKind) {
        match kind {
            FilterKind::AdvancedBlend => _ = self.advanced_blend(),
            FilterKind::Blur => _ = self.blur(),
            FilterKind::ColorChain => _ = self.color_chain(),
            FilterKind::ColorMatrix => _ = self.color_matrix(),
            FilterKind::Gamma => _ = self.gamma(),
            FilterKind::Lut => _ = self.lut(),
            FilterKind::Mode => _ = self.mode(),
            FilterKind::Morphology => _ = self.morphology(),
            FilterKind::Resample => _ = self.resample(),
        }
    }
}
