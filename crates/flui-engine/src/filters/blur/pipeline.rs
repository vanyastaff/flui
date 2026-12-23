//! The pipelines of a blur's passes, one for each entry point of the shader.

use super::generated::blur;

const _: () = {
    assert!(std::mem::size_of::<blur::BlurUniforms>() == 160);
    assert!(std::mem::offset_of!(blur::BlurUniforms, scale) == 0);
    assert!(std::mem::offset_of!(blur::BlurUniforms, origin) == 8);
    assert!(std::mem::offset_of!(blur::BlurUniforms, content) == 16);
    assert!(std::mem::offset_of!(blur::BlurUniforms, interior) == 32);
    assert!(std::mem::offset_of!(blur::BlurUniforms, texel) == 48);
    assert!(std::mem::offset_of!(blur::BlurUniforms, direction) == 56);
    assert!(std::mem::offset_of!(blur::BlurUniforms, tile_mode) == 64);
    assert!(std::mem::offset_of!(blur::BlurUniforms, far) == 68);
    assert!(std::mem::offset_of!(blur::BlurUniforms, centre) == 72);
    assert!(std::mem::offset_of!(blur::BlurUniforms, taps) == 80);
};

/// The pipelines of a blur's passes.
#[derive(Clone)]
pub(crate) struct BlurPipeline {
    /// Averages the source down to half its size (`fs_halve`).
    pub(crate) halve: wgpu::RenderPipeline,
    /// Weighs a row or a column (`fs_gauss`).
    pub(crate) gauss: wgpu::RenderPipeline,
    /// Enlarges the source to twice its size (`fs_double`).
    pub(crate) double: wgpu::RenderPipeline,
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    /// The bilinear clamping sampler every filter shares.
    pub(crate) sampler: wgpu::Sampler,
}

impl BlurPipeline {
    /// Builds the pipelines for targets of `surface_format`.
    pub(crate) fn new(
        gpu: crate::device::pipeline_device::PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samplers: &crate::filters::pass::FilterSamplers,
    ) -> Self {
        let device = gpu.device();
        let bind_group_layout = blur::WgpuBindGroup0::get_bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Blur Pipeline Layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let shader = gpu.shader_module("Blur Shader", crate::shaders::BLUR);
        let build = |label: &'static str, fs_entry: &'static str| {
            crate::filters::pass::create_fullscreen_replace_pipeline_from_module(
                gpu,
                &pipeline_layout,
                &shader,
                surface_format,
                label,
                fs_entry,
                &[],
            )
        };
        Self {
            halve: build("Blur Halve Pipeline", "fs_halve"),
            gauss: build("Blur Gaussian Pipeline", "fs_gauss"),
            double: build("Blur Double Pipeline", "fs_double"),
            bind_group_layout,
            sampler: samplers.linear.clone(),
        }
    }
}
