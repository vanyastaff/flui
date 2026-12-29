//! The pipeline that draws a two-plane Y'CbCr external texture, sampling its
//! planes in place and converting to R'G'B' in the fragment (ADR-0444).

use flui_layer::{YuvPrimaries, YuvTransfer};

use super::{textures::create_instanced_texture_pipeline, variants::BlendAssembly};
use crate::device::{
    pipeline_device::PipelineDevice,
    pipeline_table::GroupLayout,
    samples::{DepthUse, PassDepth, Samples},
};

/// The byte size of the conversion uniform: three Y'CbCr rows, three linear
/// primaries rows, and one `[luminance_r, luminance_g, luminance_b, mode]` row.
const CONVERSION_BYTES: u64 = 112;

/// The layout of what a draw binds at group 1: the sampler, the luma plane,
/// the chroma plane and the conversion rows.
pub(crate) fn planes_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    let plane = wgpu::BindingType::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: wgpu::TextureViewDimension::D2,
        multisampled: false,
    };
    gpu.bind_group_layout(
        "External YUV Planes Layout",
        &[
            entry(
                0,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
            entry(1, plane),
            entry(2, plane),
            entry(
                3,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(CONVERSION_BYTES),
                },
            ),
        ],
    )
}

/// The Y'CbCr pipeline drawing into `surface_format` in a pass at `samples`
/// and `depth_use`: `groups` are the viewport's, the planes'
/// ([`planes_bind_group_layout`]) and the clip table's, as the instanced
/// texture pipeline has its own.
pub(crate) fn create_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    groups: [&GroupLayout; 3],
    samples: Samples,
    depth_use: DepthUse,
) -> wgpu::RenderPipeline {
    let layout = gpu.pipeline_layout("External YUV Pipeline Layout", &groups.map(Some));
    create_instanced_texture_pipeline(
        gpu,
        surface_format,
        &layout,
        &BlendAssembly {
            shader: crate::shaders::TEXTURE_YUV,
            blend_state: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            entry_point: "fs_main",
            constants: &[],
        },
        "External YUV Pipeline",
        samples,
        PassDepth::passthrough(depth_use),
    )
}

pub(crate) use crate::resources::external_textures::YuvConversionKey;

/// The conversion parameters of `key` in a uniform buffer, filled where it is
/// created, so a draw writes nothing to the queue for them.
pub(crate) fn conversion_buffer(device: &wgpu::Device, key: YuvConversionKey) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("External YUV Conversion"),
        size: CONVERSION_BYTES,
        usage: wgpu::BufferUsages::UNIFORM,
        mapped_at_creation: true,
    });
    let yuv_rows: [[f32; 4]; 3] = if key.p010 {
        key.color.rgb_rows_p010()
    } else {
        key.color.rgb_rows()
    };
    let primaries_rows = key.color.primaries_to_srgb_rows();
    let lum = key.color.primaries.luminance();
    let mode = match (key.color.primaries, key.color.transfer) {
        (YuvPrimaries::Bt709, YuvTransfer::Sdr) => 0.0,
        (_, YuvTransfer::Pq) => 2.0,
        (_, YuvTransfer::Hlg) => 3.0,
        _ => 1.0,
    };
    let block: [[f32; 4]; 7] = [
        yuv_rows[0],
        yuv_rows[1],
        yuv_rows[2],
        primaries_rows[0],
        primaries_rows[1],
        primaries_rows[2],
        [lum[0], lum[1], lum[2], mode],
    ];
    buffer
        .slice(..)
        .get_mapped_range_mut()
        .expect("BUG: a buffer created mapped is mapped over its whole size")
        .copy_from_slice(bytemuck::cast_slice(&block));
    buffer.unmap();
    buffer
}
