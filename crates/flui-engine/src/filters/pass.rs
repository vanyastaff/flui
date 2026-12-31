//! The pipeline builders and the sampler that vertex-less fullscreen `BlendState::REPLACE` passes share.

use crate::{
    device::{
        pipeline_descriptor::{PipelineDescriptor, Stage},
        pipeline_device::PipelineDevice,
        pipeline_table::{GroupLayout, PipelineLayout},
        shader::Shader,
    },
    shaders::ShaderText,
};

/// The sampler of the filters that read between texels, bilinear and clamped to the edge, which they share.
pub(crate) fn filter_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("FLUI Filter Linear Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    })
}

/// Inputs for compiling a single-entry vertex-less fullscreen replace pipeline.
#[derive(Clone, Copy)]
pub(crate) struct FullscreenPipelineSpec<'a> {
    pub(crate) label: &'static str,
    pub(crate) bind_group_layouts: &'a [Option<&'a GroupLayout>],
    pub(crate) shader: ShaderText,
    pub(crate) surface_format: wgpu::TextureFormat,
    pub(crate) constants: &'a [(&'a str, f64)],
}

/// Compile a vertex-less fullscreen `BlendState::REPLACE` pipeline (`vs_main` ->
/// `fs_entry`) from an already-created `PipelineLayout` and `Shader`.
pub(crate) fn create_fullscreen_replace_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    layout: &PipelineLayout,
    shader: &Shader,
    surface_format: wgpu::TextureFormat,
    label: &'static str,
    fs_entry: &'static str,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    gpu.render_pipeline(
        layout,
        &PipelineDescriptor {
            label,
            vertex: Stage::new(shader, "vs_main"),
            buffers: &[],
            fragment: Some((
                Stage::new(shader, fs_entry).with_constants(constants),
                &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            )),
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
        },
    )
}

/// Create the `PipelineLayout` and `Shader` for `spec` and compile its
/// `vs_main` -> `fs_main` fullscreen `BlendState::REPLACE` render pipeline.
pub(crate) fn create_fullscreen_replace_pipeline(
    gpu: PipelineDevice<'_>,
    spec: FullscreenPipelineSpec<'_>,
) -> wgpu::RenderPipeline {
    let pipeline_layout = gpu.pipeline_layout(spec.label, spec.bind_group_layouts);
    let shader = gpu.shader(spec.label, spec.shader);
    create_fullscreen_replace_pipeline_from_module(
        gpu,
        &pipeline_layout,
        &shader,
        spec.surface_format,
        spec.label,
        "fs_main",
        spec.constants,
    )
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "testing")]
    #[test]
    fn the_filters_share_one_sampler() {
        let device = crate::tests::support::noop_device();
        let set = crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        let filters = set.filters(&device);

        let linear = &filters.blur().sampler;
        assert_eq!(linear, &filters.lut().sampler);
        assert_eq!(linear, &filters.resample().sampler);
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
            ("LUT_1D", shaders::LUT_1D),
            ("LUT_3D", shaders::LUT_3D),
            ("MORPHOLOGY", shaders::MORPHOLOGY),
            ("RESAMPLE", shaders::RESAMPLE),
        ];
        for (name, shader) in fullscreen {
            let wgsl = shader.wgsl();
            assert!(
                wgsl.contains("@builtin(vertex_index)"),
                "{name} must synthesize fullscreen vertices from @builtin(vertex_index)"
            );
            assert!(
                !wgsl.contains(", 6>") && !wgsl.contains(",6>"),
                "{name} must not retain a 6-vertex quad lookup array"
            );
        }
        for (name, shader) in [
            ("COLOR_MATRIX", shaders::COLOR_MATRIX),
            ("MORPHOLOGY", shaders::MORPHOLOGY),
            ("LUT_1D", shaders::LUT_1D),
            ("LUT_3D", shaders::LUT_3D),
            ("RESAMPLE", shaders::RESAMPLE),
        ] {
            assert_eq!(
                shader.wgsl().matches("@location(").count(),
                1,
                "{name} reads pixel position directly and must emit only the fragment @location(0) target"
            );
        }
    }
}
